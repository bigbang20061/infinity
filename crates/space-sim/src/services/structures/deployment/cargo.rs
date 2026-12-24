//! Upwell custody and timers for ui/services/structure/structureDeployment.py.
//! game.structures references a single game.items root; no services or core installation.
use super::*;
use crate::services::{combat::loaded::LoadedHolds, inventory::{hold_storage as holds, stacks}};
use infinity_core::consts::{FLAG_CARGO, IX_FLAG, IX_LOCATION_ID, IX_OWNER_ID, IX_STACK_SIZE, IX_SINGLETON};
use infinity_sde::Sde;
use infinity_service::items::{custody, load_items, notify_owner_item_change};
use dao::items::{loading::{Item, ItemQuery}, parent_locks::{LockRequest, LockStrength}};
use rpc::Anchor;

async fn item(tx:&impl Executor, sde:&Sde, id:i64)->Result<Item,CallError> {
    load_items(tx,sde,ItemQuery::Id(id)).await?.into_iter().next().ok_or_else(invalid)
}

pub(super) async fn anchor(c:&Client, request:Anchor)->Result<(),CallError> {
    let id=request.id;
    let type_id=item(&c.db,&c.sde,id).await?.type_id;
    let def=c.sde.structures.get(type_id).ok_or_else(invalid)?;
    let system=c.session.int("solarsystemid").ok_or_else(invalid)?;
    let map=c.sde.map.system(system).ok_or_else(invalid)?;
    // Triglavian Collective and Pochven (factions and regions in the native SDE).
    require(map.faction_id!=Some(500026) && map.region_id!=Some(10000070))?;
    require(def.core_type_id>0 && !c.sde.structures.anchor_blocked(system as i32))?;
    require(!def.disallow_in_high_sec || !infinity_service::security::highsec_system(&c.sde,system))?;
    move_root(c,id,type_id,Some(request)).await
}

pub(crate) async fn scoop(c:&mut Client, id:i64)->Option<CallResult> {
    match dao::items::loading::load_items(&c.db,ItemQuery::Id(id)).await {
        Err(e)=>Some(Err(db_err(e))),
        Ok(items)=>{
            let type_id=items.first()?.type_id;
            c.sde.structures.get(type_id)?;
            Some(move_root(c,id,type_id,None).await.map(|()|Value::None))
        }
    }
}

async fn move_root(c:&Client,id:i64,type_id:i32,request:Option<Anchor>)->Result<(),CallError> {
    let who=Identity::from_session(&c.session);
    let system=c.session.int("solarsystemid").ok_or_else(invalid)?;
    let ship=who.ship_id.ok_or_else(invalid)?;
    require(who.station_id.is_none() && who.system_id==Some(system))?;
    let world=&c.world;
    let armed=LoadedHolds::arm(world,&[(system,ship)],invalid()).await?;
    let _ship=world.lock_ship(ship).await;
    let mut holds=LoadedHolds::lock(world,armed,invalid()).await?;
    let guard=world.lock_structures(system).await;
    let position=if let Some(a)=&request {
        let p=guard.position(ship,who.char_id,i64::from(type_id),a.dx,a.dz).await.map_err(|_|invalid())?;
        require(p.iter().all(|v|v.is_finite()))?;
        Some(p)
    } else {
        let range=guard.scoop_range(ship,who.char_id,id).await.map_err(|_|invalid())?;
        require(range<=2500.0)?;
        None
    };
    let settlement=holds.settlement();
    holds.may_execute();
    let result=c.db.transaction(|tx,out:&mut Outbox|{
        let (sde,settlement,request)=(c.sde.clone(),settlement.clone(),request.clone());
        Box::pin(async move {
            authorize(tx,who,None,ROLE_STATION_MANAGER,true).await?;
            let binding=if let Some(a)=&request {
                Some(lock_binding(tx,who.corp_id,a.profile,false).await?)
            } else {None};
            let requests=[ship,id].map(|item_id|LockRequest{item_id,strength:LockStrength::Update});
            let locks=custody::lock_items(tx,&sde,&requests,&[]).await?;
            settlement.settle_in(tx,out).await?;
            settlement.refresh_cargo_on_commit(out);
            let src=item(tx,&sde,id).await?;
            require(src.type_id==type_id && src.binding_owner.is_none() && src.quantity>0 && !src.singleton)?;
            require(store::empty(tx,id).await?)?;
            let result=if let Some(a)=request {
                require(src.owner_id==who.char_id && src.location_id==ship && src.flag_id==FLAG_CARGO)?;
                let split_item;
                let root=if src.quantity==1 {&src} else {
                    let split=stacks::split_stack(tx,&sde,Some(&locks),&src,1,who.char_id,ship,FLAG_CARGO,false).await?;
                    notify_owner_item_change(out,&item(tx,&sde,id).await?,who.char_id,[(IX_STACK_SIZE,Value::Int(src.quantity))]);
                    split_item=item(tx,&sde,split).await?;
                    &split_item
                };
                let [x,y,z]=position.ok_or_else(invalid)?;
                require(dao::items::sovereignty::place(tx,root,system,who.corp_id,[x,y,z]).await?)?;
                let now=filetime_now();
                let row=Structure {
                    structure_id:root.item_id, type_id:i64::from(type_id), solar_system_id:system,
                    owner_corp_id:who.corp_id, alliance_id:store::alliance(tx,who.corp_id).await?,
                    profile_id:binding.ok_or_else(invalid)?.profile_id,
                    deployed_by:who.char_id,created_at:now,revision:1,
                    x,y,z,yaw:a.yaw,name:a.name,description:a.description,
                    reinforce_weekday:a.weekday,reinforce_hour:a.hour,
                    state:115,upkeep_state:2,timer_start:Some(now),timer_end:Some(now+900*FILETIME_SECOND),
                    phase_generation:1,unanchor_generation:0,unanchor_at:None,core_item_id:None,fuel_expires_at:None,
                };
                require(store::rename(tx,&row).await? && store::insert(tx,&row).await?)?;
                jobs::Deadline::phase(&row).ok_or_else(invalid)?.schedule(tx).await?;
                Some(row)
            } else {
                require(src.owner_id==who.corp_id && src.location_id==system && src.quantity==1 && src.flag_id==0)?;
                let add=holds::Addition{type_id,singleton:false,quantity:1};
                holds::check_destination(tx,&sde,who.char_id,ship,FLAG_CARGO,&[add],holds::Replaced::default(),holds::CapacitySource::Current).await?;
                require(store::scoop(tx,id,who.corp_id,system,ship,who.char_id).await?)?;
                None
            };
            let moved=item(tx,&sde,result.as_ref().map_or(id,|r|r.structure_id)).await?;
            notify_owner_item_change(out,&moved,who.char_id,[(IX_LOCATION_ID,Value::Int(src.location_id)),
                (IX_FLAG,Value::Int(i64::from(src.flag_id))),(IX_OWNER_ID,Value::Int(src.owner_id))].into_iter()
                .chain(moved.singleton.then_some((IX_SINGLETON,Value::Int(0)))));
            Ok::<_,CallError>(result)
        })
    },|value,out|async move {dispatch_world(value,out,world)}).await?;
    holds.commit(world,&[]).await;
    if let Some(r)=result {
        scheduler::wake();
        notices::publish(world,&r,notices::Event::State);
        guard.publish(r,false).await.map_err(db_err)
    } else {
        guard.scooped(id).await.map_err(db_err)
    }
}
