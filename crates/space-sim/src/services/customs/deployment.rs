//! ship.Drop and Scoop from menusvc.py, using game.items custody. Only one
//! gantry per request, never a whole stack or a completed customs office.
use super::*;
use crate::services::{combat::loaded::LoadedHolds,inventory::{hold_storage as holds,stacks}};
use infinity_storage::dao::items::parent_locks::{LockRequest,LockStrength};
use infinity_service::items::{custody,notify_owner_item_change};
use infinity_core::consts::{IX_STACK_SIZE,IX_LOCATION_ID,IX_FLAG,IX_OWNER_ID};

pub(super) async fn present(c:&Client,who:Identity,row:Office,near:bool)->Result<(),CallError>{
    let ship=who.ship_id.ok_or_else(invalid)?;
    require(who.corp_id==row.owner_id && c.session.int("solarsystemid")==Some(row.system_id) && who.station_id.is_none())?;
    require(c.world.with(row.system_id,move |s|{
        s.ball(ship).is_some_and(|b|b.char_id==Some(who.char_id) && b.cloak==0)
            && s.customs_distance(ship,row.item_id).is_some_and(|v|!near || v<3000.0)
    }).await==Some(true))
}
pub(super) async fn empty(tx:&impl Executor,id:i64)->Result<(),CallError>{
    require(dao::items::loading::load_items(tx,ItemQuery::Location(id)).await?.is_empty())
}

pub(crate) async fn deploy(c:&Client,id:i64,qty:i64,behalf:Option<i64>)->Result<i64,CallError>{
    let who=Identity::from_session(&c.session);
    require(qty==1 && behalf==Some(who.corp_id))?;
    transfer(c,id,None).await
}
pub(crate) async fn scoop(c:&mut Client,id:i64)->Option<CallResult>{
    match store::get(&c.db,id).await {
        Ok(None)=>None,
        Err(e)=>Some(Err(db_err(e))),
        Ok(Some(r)) if r.state==FREE && r.type_id==GANTRY=>Some(transfer(c,id,Some(r)).await.map(|_|Value::None)),
        Ok(Some(_))=>Some(Err(invalid())),
    }
}
async fn transfer(c:&Client,id:i64,scoop:Option<Office>)->Result<i64,CallError>{
    let who=Identity::from_session(&c.session);
    let system=c.session.int("solarsystemid").ok_or_else(invalid)?;
    let ship=who.ship_id.ok_or_else(invalid)?;
    require(who.station_id.is_none() && who.system_id==Some(system))?;
    let world=c.world.clone();
    let armed=LoadedHolds::arm(&world,&[(system,ship)],invalid()).await?;
    let _guard=world.lock_ship(ship).await;
    let (planet,position)=if let Some(row)=scoop {
        present(c,who,row,true).await?;
        (row.planet_id,[row.x,row.y,row.z])
    } else {orbits::target(c,who,system,ship).await?};
    let mut holds=LoadedHolds::lock(&world,armed,invalid()).await?;
    let settlement=holds.settlement();
    holds.may_execute();
    let row=c.db.transaction(|tx,out:&mut Outbox|{
        let (sde,settlement)=(c.sde.clone(),settlement.clone());
        Box::pin(async move {
            authorize(tx,&sde,who).await?;
            if scoop.is_some(){require(store::lock(tx,id).await?==scoop)?;}
            let requests=[ship,id].map(|item_id|LockRequest{item_id,strength:LockStrength::Update});
            let locks=custody::lock_items(tx,&sde,&requests,&[]).await?;
            settlement.settle_in(tx,out).await?;
            settlement.refresh_cargo_on_commit(out);
            let src=one(tx,&sde,id).await?;
            require(src.type_id==GANTRY && src.binding_owner.is_none() && src.quantity>0)?;
            let row=if let Some(r)=scoop {
                require(src.owner_id==who.corp_id && src.location_id==system && src.singleton && src.quantity==1)?;
                empty(tx,id).await?;
                let add=holds::Addition{type_id:GANTRY,singleton:true,quantity:1};
                holds::check_destination(tx,&sde,who.char_id,ship,FLAG_CARGO,&[add],holds::Replaced::default(),holds::CapacitySource::Current).await?;
                require(store::remove(tx,&r).await?)?;
                require(dao::starbases::relocate(tx,&src,who.char_id,ship,FLAG_CARGO).await?)?;
                r
            } else {
                require(src.owner_id==who.char_id && src.location_id==ship && src.flag_id==FLAG_CARGO)?;
                let item=if src.quantity==1 {src.clone()} else {
                    require(!src.singleton)?;
                    let split=stacks::split_stack(tx,&sde,Some(&locks),&src,1,who.char_id,ship,FLAG_CARGO,true).await?;
                    notify_owner_item_change(out,&one(tx,&sde,id).await?,who.char_id,[(IX_STACK_SIZE,Value::Int(src.quantity))]);
                    one(tx,&sde,split).await?
                };
                require(dao::items::sovereignty::place(tx,&item,system,who.corp_id,position).await?)?;
                let r=Office{item_id:item.item_id,planet_id:planet,system_id:system,owner_id:who.corp_id,type_id:GANTRY,
                    state:FREE,generation:0,due:None,updated_at:filetime_now(),x:position[0],y:position[1],z:position[2]};
                require(store::insert(tx,&r).await?)?;
                r
            };
            notify_owner_item_change(out,&one(tx,&sde,row.item_id).await?,who.char_id,
                [(IX_LOCATION_ID,Value::Int(src.location_id)),(IX_FLAG,Value::Int(i64::from(src.flag_id))),(IX_OWNER_ID,Value::Int(src.owner_id))]);
            Ok::<_,CallError>(row)
        })
    },|row,out|async move {dispatch_world(row,out,&c.world)}).await?;
    holds.commit(&world,&[]).await;
    world.project_customs(row,scoop.is_some()).await.map_err(db_err)?;
    Ok(row.item_id)
}
