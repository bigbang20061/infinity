//! Isolated game.jobs / game.items scenario for orbitalMaterialUI.py. Drive
//! stale and early delivery without sleeping or starting scheduler workers.
use super::*;
use crate::services::tests::fixture;
use infinity_core::consts::FLAG_HANGAR;

async fn finish(tx:&impl Executor,row:Office)->Result<Office,CallError>{
    let d=Deadline::of(&row).unwrap();
    assert!(advance(tx,d,d.due-1,true).await?.is_none());
    let result=advance(tx,d,d.due,true).await?.unwrap();
    assert!(advance(tx,d,d.due+1,true).await?.is_none());
    assert!(dao::jobs::lock_job(tx,&d.id()).await?.is_none());
    Ok(result)
}

#[tokio::test]
#[ignore="requires isolated game database with SDE"]
async fn orbital_exclusion_upgrade_replay_and_personal_salvage(){
    let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde=crate::tests::shared_sde(&db).await;
    let pilot=fixture::create(&db).await.unwrap();
    let owner=pilot.character;
    let home = sde.map.stations().find(|s| s.solar_system_id.is_some() && s.region_id.is_some()
        && s.constellation_id.is_some()).unwrap().station_id;
    crate::dao::set_customs_home(&db, owner, home).await;
    let corp=fixture::create_corporation(&db,owner,home).await.unwrap();
    let now=filetime_now();
    let world=World::new(db.clone(),sde.clone(),1);
    let result=db.transaction(|tx,out:&mut Outbox|{
        let sde=sde.clone();
        Box::pin(async move {
            let system=30000142;
            let pos=[100.0,200.0,300.0];
            let id=dao::items::creation::positioned(tx,GANTRY,corp,system,pos).await?;
            let p=id+1_000_000_000;
            let free=Office{item_id:id,planet_id:p,owner_id:corp,system_id:system,type_id:GANTRY,
                state:FREE,due:None,generation:0,updated_at:now,x:pos[0],y:pos[1],z:pos[2]};
            assert!(store::insert(tx,&free).await?);
            assert!(store::occupied(tx,&[p]).await?.is_empty());
            let start=begin(tx,&free,ANCHORING,now,now+5*FILETIME_SECOND).await?;
            let rival=dao::items::creation::positioned(tx,GANTRY,corp,system,pos).await?;
            let other=Office{item_id:rival,..free};
            assert!(store::insert(tx,&other).await?);
            assert!(begin(tx,&other,ANCHORING,now,now+5*FILETIME_SECOND).await.is_err());
            let anchored=finish(tx,start).await?;
            let undo=begin(tx,&anchored,UNANCHORING,anchored.updated_at,anchored.updated_at+900*FILETIME_SECOND).await?;
            assert_eq!(store::occupied(tx,&[p]).await?,vec![p]);
            let returned=finish(tx,undo).await?;
            assert_eq!(returned.state,FREE);
            assert!(store::remove(tx,&returned).await?);
            dao::items::inventory::delete(tx,id).await?;
            let stage=begin(tx,&other,ANCHORING,now,now+5*FILETIME_SECOND).await?;
            let platform=finish(tx,stage).await?;
            assert!(bays::consume(tx,out,&sde,&platform).await.is_err());
            for ty in MATERIALS {
                dao::items::transfers::insert(tx, ty, corp, rival, 151, i64::from(REQUIRED)).await?;
            }
            bays::consume(tx,out,&sde,&platform).await?;
            deployment::empty(tx,rival).await?;
            let upgrade=begin(tx,&platform,UPGRADING,platform.updated_at,platform.updated_at+900*FILETIME_SECOND).await?;
            let office=finish(tx,upgrade).await?;
            assert_eq!(one(tx,&sde,rival).await?.type_id,POCO);
            assert_eq!(store::settings(tx,rival).await?,DEFAULTS);
            let at=office.updated_at;
            let due=exit_time(&office,23,at);
            assert!((at+FILETIME_DAY..at+2*FILETIME_DAY).contains(&due));
            assert!((due.rem_euclid(FILETIME_DAY)-23*FILETIME_HOUR).abs()<=FILETIME_HOUR || due.rem_euclid(FILETIME_DAY)==0);
            let protected=begin(tx,&office,REINFORCED,at,due).await?;
            assert!(store::configure(tx,rival,&Settings{hour:5,..DEFAULTS}).await?);
            assert_eq!(store::get(tx,rival).await?,Some(protected));
            assert!(destroy(tx,out,&sde,rival).await.is_err());
            assert_eq!(finish(tx,protected).await?.state,ANCHORED);
            dao::items::transfers::insert(tx, MATERIALS[0], owner, rival, FLAG_HANGAR, 3).await?;
            let cargo=load_items(tx,&sde,ItemQuery::Location(rival)).await?.remove(0);
            destroy(tx,out,&sde,rival).await?;
            assert!(store::occupied(tx,&[p]).await?.is_empty());
            let safe=one(tx,&sde,cargo.item_id).await?;
            assert_eq!((safe.owner_id,safe.location_id,safe.flag_id,safe.quantity),(owner,home,FLAG_HANGAR,3));
            dao::items::inventory::delete(tx,cargo.item_id).await?;
            dao::items::inventory::delete(tx,rival).await?;
            Ok::<_,CallError>(())
        })
    },|v,out|async move {dispatch_world(v,out,&world)}).await;
    fixture::cleanup_corporation(&db,corp,&[owner],0).await.unwrap();
    fixture::cleanup(&db,pilot).await.unwrap();
    result.unwrap();
}
