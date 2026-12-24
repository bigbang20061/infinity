//! importExportUI.py keys, rate boundaries and the actual two-ledger transaction.
use super::*;
#[cfg(all(feature="tests-content",feature="tests-ships"))]
use infinity_storage::dao::customs::Office;
use Value::{Dict,Int,Float};

#[cfg(all(feature="tests-content",feature="tests-ships"))]
mod native;

#[test]
fn rates_and_rounding(){
    assert_eq!([0,1,2,3,4,5].map(empire_rate),[0.10,0.09,0.08,0.07,0.06,0.05]);
    assert_eq!(Rates{npc:empire_rate(5),corp:1.}.total(),1.05);
    assert_eq!([-5.,-0.02,-0.01,0.,0.01,5.].map(band),[2,3,4,4,5,6]);
    let half=IskAmount::from_cents(250).unwrap();
    assert_eq!(charge(half,0.17).unwrap().cents(),43);
    assert_eq!(charge(half,0.29).unwrap().cents(),73);
    assert_eq!(charge(half,0.).unwrap().cents(),0);
    assert_eq!(charge(IskAmount::from_whole_isk(600000).unwrap(),0.17).unwrap().cents(),10200000);
}
#[test]
fn orbital_keys_are_not_types(){
    let stack=i64::from(i32::MAX)+1;
    let data=Dict(vec![(Int(stack),Int(2))]);
    let empty=Dict(vec![]);
    let args=[Int(1),data.clone(),empty.clone(),Float(0.0)];
    assert_eq!(parse(&args).unwrap().imports[&stack],2);
    assert!(parse(&[Int(1),empty.clone(),data.clone(),Float(0.)]).is_err());
    assert!(parse(&[Int(1),data,empty.clone(),Float(f64::NAN)]).is_err());
    for entries in [vec![],vec![(Int(1),Int(0))],vec![(Int(1),Int(1)),(Int(1),Int(2))]] {
        assert!(parse(&[Int(1),Dict(entries),empty.clone(),Float(0.)]).is_err());
    }
}

#[cfg(all(feature="tests-content",feature="tests-ships"))]
#[tokio::test]
#[ignore="requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn exchange_isolated_stock_quote_and_wallet_rollback(){
    use crate::{db::Db,services::tests::fixture};
    use infinity_core::consts::FLAG_HANGAR;
    use infinity_storage::dao::{items::{creation,transfers,loading::{load_items,ItemQuery}},
        planetary::{save,network,Network,Pin},wallets::characters as cash};
    crate::tests::init_config();
    let db=Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde=crate::tests::shared_sde(&db).await;
    let system=30_000_142;
    let hull=sde.types.iter().find(|v|v.name.as_deref()==Some("Epithal")&&v.published==Some(true)).unwrap().type_id;
    let f=fixture::create_ship(&db,hull,fixture::ShipLocation::Space{system},&[]).await.unwrap();
    let owner=f.character;
    let ship=f.ship;
    let prior=cash::balance(&db,owner).await.unwrap();
    let result=crate::tests::catch_scenario(async {
        let _market=infinity_economy::market::lock().await;
        let rolled:Result<(),CallError>=db.transaction(move|tx,out:&mut Outbox|{
            let sde=sde.clone();
            Box::pin(async move {
                // Exercise actual writes but deliberately abort after inspecting them.
                let root=creation::positioned(tx,customs::INTERBUS,customs::INTERBUS_OWNER,system,[1.,2.,3.]).await.unwrap();
                let o=Office{item_id:root,planet_id:root,system_id:system,owner_id:customs::INTERBUS_OWNER,
                    type_id:customs::INTERBUS,state:customs::ANCHORED,due:None,generation:1,updated_at:filetime_now(),x:1.,y:2.,z:3.};
                assert!(customs::insert(tx,&o).await.unwrap());
                let o=Endpoint::from(o);
                let me=Identity{char_id:owner,ship_id:Some(ship),corp_id:1,station_id:None,system_id:Some(system)};
                let ty=super::super::MATERIALS[0];
                let port=*sde.planetary.pins.iter().find(|(_,v)|v.group_id==infinity_sde::planetary::GROUP_SPACEPORT).unwrap().0;
                let pin=Pin{pin_id:root,type_id:port,contents:Goods::from([(ty,2)]),..Default::default()};
                let colony=Network{owner,planet:root,time:filetime_now(),pins:BTreeMap::from([(root,pin)]),..Default::default()};
                assert!(save::delta(tx,&Network::default(),&colony).await.unwrap());
                let a=transfers::insert(tx,ty,owner,root,FLAG_HANGAR,1).await.unwrap();
                let b=transfers::insert(tx,ty,owner,root,FLAG_HANGAR,3).await.unwrap();
                let foreign=transfers::insert(tx,ty,owner+1,root,FLAG_HANGAR,9).await.unwrap();
                // A full bay accepts a swap, not a one-way overflow. Capacity
                // counts the actor's stock only, even at a shared root.
                let mut bay=Bay::load(tx,&sde,&o,owner).await.unwrap();
                let cap=700; // 35000 m³ / 50 m³ per P4.
                let extra=Goods::from([(ty,cap-3)]);
                assert!(bay.check(&sde,&extra).is_err());
                bay.take(a,1).unwrap();
                bay.check(&sde,&extra).unwrap();
                let mut r=Request{pin:root,imports:BTreeMap::from([(a,1),(b,2)]),exports:Goods::from([(ty,1)]),quote:0.16};
                let start=IskAmount::from_whole_isk(1_000_000).unwrap();
                cash::set(tx,owner,start).await.unwrap();
                assert!(matches!(execute(tx,out,&sde,me,o,&r).await,Err(CallError::User{msg,..}) if msg=="TaxChanged"));
                r.quote=0.17;
                r.imports.insert(foreign,1);
                assert!(execute(tx,out,&sde,me,o,&r).await.is_err());
                r.imports.remove(&foreign);
                r.exports.insert(ty,3);
                assert!(execute(tx,out,&sde,me,o,&r).await.is_err());
                assert_eq!(cash::balance(tx,owner).await.unwrap(),start);
                r.exports.insert(ty,1);
                execute(tx,out,&sde,me,o,&r).await.unwrap();
                assert_eq!(cash::balance(tx,owner).await.unwrap().wire_isk(),490000.);
                let saved=network::load(tx,owner,root).await.unwrap().unwrap();
                assert_eq!(saved.pins[&root].contents[&ty],4);
                let stock=load_items(tx,ItemQuery::OwnerLocationFlag(owner,root,FLAG_HANGAR)).await.unwrap();
                assert_eq!(stock.iter().map(|v|v.quantity).sum::<i64>(),2);
                assert!(!stock.iter().any(|v|v.item_id==a));
                assert_eq!(load_items(tx,ItemQuery::Id(foreign)).await.unwrap()[0].quantity,9);
                // Import can be paid; the following export cannot. This error
                // must roll back all writes, including the earlier debit.
                r.imports=BTreeMap::from([(b,1)]);
                r.exports.insert(ty,2);
                let error=execute(tx,out,&sde,me,o,&r).await.unwrap_err();
                assert!(matches!(error,CallError::User{..}));
                Err::<(),CallError>(error)
            })
        },|_:(),_:Outbox|async {panic!("insufficient funds must not dispatch")}).await;
        assert!(matches!(rolled,Err(CallError::User{..})));
        assert_eq!(cash::balance(&db,owner).await.unwrap(),prior);
        assert!(network::colonies(&db,owner).await.unwrap().is_empty());
    }).await;
    fixture::cleanup_ship(&db,None,f).await.unwrap();
    if let Err(panic)=result{std::panic::resume_unwind(panic);}
}
