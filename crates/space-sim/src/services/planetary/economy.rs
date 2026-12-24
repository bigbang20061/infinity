//! Command-center deployment and launch charges from clientColony.py and commandPin.py.
//! Uses locked game.items, wallet journal and pi_launches. No customs-office policy.
use super::*;
use infinity_core::isk::IskAmount;
use infinity_economy::wallets::{self,ownership::FinancialOwner};
use infinity_storage::dao::{characters,items::{self,loading::ItemQuery,quantities::QuantityChange},wallets::journal::Entry};
use infinity_service::items::{load_items,notify_owner_item_change,notify_owner_item_removed};
/// appConst.py planetary export and construction ledger entries.
const EXPORT:i32=97;
const BUILD:i32=98;
/// commandPin.py launch tax rate and SDE export scalar.
const RATE:f64=0.05;
const EXPORT_COST:i32=1639;
/// SDE Interplanetary Consolidation.
const CONSOLIDATION:i32=2495;

pub(super) async fn deploy(tx:&impl Executor,out:&mut Outbox,sde:&Sde,me:Identity,planet:Planet,skills:&infinity_service::skills::SkillSnapshot,item:i64,ty:i32)->ResultOf<()>{
    let bad=||refuse(MSG_CANNOT_BUILD_COMMAND_PIN);
    let ship=me.ship_id.filter(|_|me.station_id.is_none()&&me.system_id==Some(planet.system)).ok_or_else(||refuse(MSG_CANNOT_BUILD_COMMAND_PIN_WITHOUT_SHIP))?;
    if !characters::ship::lock_location(tx,me.char_id,None,ship,None,planet.system).await?{return Err(bad())}
    let max=1+skills.level(CONSOLIDATION);
    if network::colonies(tx,me.char_id).await?.len()>=max as usize{
        return Err(user_error(MSG_CANNOT_PLACE_COMMAND_CENTER_NOT_ENOUGH_SKILL,vec![("maxPlanets".into(),int(max))]))
    }
    let mut row=load_items(tx,sde,ItemQuery::IdAt(item,ship)).await?.pop().filter(|v|{
        v.owner_id==me.char_id&&v.type_id==ty&&v.quantity>0&&!v.singleton&&v.binding_owner.is_none_or(|owner|owner==me.char_id)
        &&matches!(v.flag_id,FLAG_CARGO|FLAG_SPECIALIZED_COMMAND_CENTER_HOLD|FLAG_COLONY_RESOURCES_HOLD)
    }).ok_or_else(bad)?;
    let left=row.quantity-1;
    let change=QuantityChange::new(&row,(left>0).then_some(left));
    if !items::quantities::apply(tx,&BTreeMap::from([(item,change)])).await?{return Err(bad())}
    if left==0{notify_owner_item_removed(out,row,me.char_id);}else{
        row.quantity=left;
        notify_owner_item_change(out,&row,me.char_id,[(IX_QUANTITY,Value::Int(left+1))]);
    }
    Ok(())
}
async fn charge(tx:&impl Executor,out:&mut Outbox,n:&Network,cost:IskAmount,entry_type_id:i32)->ResultOf<()>{
    if cost.is_zero(){return Ok(())}
    if entry_type_id==BUILD&&wallets::balance(tx,n.owner).await?<cost{
        return Err(user_error(MSG_CANNOT_BUILD_NOT_ENOUGH_CASH,vec![("cost".into(),Value::Float(cost.wire_isk()))]))
    }
    let entry=Entry{actor_id:n.owner,entry_type_id,owner_id1:n.owner,owner_id2:n.planet,reference_id:n.planet,created_at:n.time,description:"",market_transaction_id:None,order_id:None,side:0};
    wallets::journal::debit(tx,out,FinancialOwner::cash(n.owner),cost,&entry).await
}
pub(super) async fn construction(tx:&impl Executor,out:&mut Outbox,n:&Network,cost:IskAmount)->ResultOf<()>{charge(tx,out,n,cost,BUILD).await}

pub(super) async fn launch(tx:&impl Executor,out:&mut Outbox,sde:&Sde,n:&mut Network,id:i64,goods:&Goods)->ResultOf<launch::Launch>{
    if goods.is_empty(){return Err(refuse(MSG_PLEASE_SELECT_COMMODITIES_TO_LAUNCH))}
    if n.pins.is_empty(){return Err(refuse(MSG_CANNOT_LAUNCH_WITHOUT_COLONY))}
    let p=pin(n,id)?;
    if !p.is_cc{return Err(refuse(MSG_CAN_ONLY_LAUNCH_FROM_COMMAND_CENTERS))}
    if p.last_launch_time.is_some_and(|t|t.saturating_add(FILETIME_MINUTE)>n.time){return Err(refuse(MSG_CANNOT_LAUNCH_COMMAND_PIN_NOT_READY))}
    let cap=sde.types.get(pi::TYPE_LAUNCH_CONTAINER).and_then(|v|v.capacity).ok_or_else(invalid)?;
    if inventory::volume(sde,goods)?>inventory::capacity(sde,p)?.min(inventory::units(cap)?){return Err(notify_error(INSUFFICIENT_CAPACITY))}
    let multiplier=attr(sde,p.type_id,EXPORT_COST)?;
    let mut cost=0.0;
    for (&t,&q) in goods{
        if p.contents.get(&t).is_none_or(|have|*have<q){return Err(refuse(MSG_CANNOT_LAUNCH_COMMODITIES_NOT_FOUND))}
        cost+=q as f64*multiplier*sde.planetary.commodities.get(&t).ok_or_else(invalid)?.export_tax;
    }
    charge(tx,out,n,IskAmount::from_isk(cost*RATE)?,EXPORT).await?;
    let row=crate::space::planetary_launch::create(tx,out,sde,n.owner,n.planet,n.time,goods).await?;
    launch::insert(tx,&row).await?;
    let now=n.time;
    let p=pin_mut(n,id)?;
    for (&t,&q) in goods{inventory::debit(&mut p.contents,t,q)?;}
    p.last_launch_time=Some(now);
    notify_launches(out,n.owner);
    Ok(row)
}
