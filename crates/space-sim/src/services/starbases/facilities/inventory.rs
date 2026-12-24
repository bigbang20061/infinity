//! CHA division permissions and SMA hull custody. Only named ship roots
//! cross the array boundary; fittings and cargo keep their original parent.
use super::*;
use bays::{Operation,notify,merge,requests};
use crate::services::inventory::{hold_storage as storage,holds};
use infinity_core::consts::{FLAG_SHIP_HANGAR,MAX_STACK_QUANTITY};
use std::collections::BTreeMap;

pub(crate) async fn bind(c:&mut Client,id:i64)->Result<bool,CallError>{
    let Some(f)=rows::get(&c.db,id,false).await? else{return Ok(false)};
    apply(c,&f,Operation::Root).await?;
    Ok(true)
}
pub(crate) async fn scoop(c:&mut Client,id:i64)->Option<CallResult>{
    let f=match rows::get(&c.db,id,false).await {Ok(f)=>f?,Err(e)=>return Some(Err(e.into()))};
    Some(apply(c,&f,Operation::Scoop).await)
}
pub(crate) async fn inventory(c:&mut Client,call:&Call<'_>,destination:i64)->Option<CallResult>{
    let f=match rows::get(&c.db,destination,false).await {
        Err(e)=>return Some(Err(e.into())),Ok(Some(f))=>f,
        Ok(None)=>{
            if !matches!(call.method,"Add"|"MultiAdd"|"MultiMerge"){return None;}
            let source=call.args.get(1)?.as_int()?;
            match rows::get(&c.db,source,false).await {Err(e)=>return Some(Err(e.into())),Ok(f)=>f?}
        }
    };
    Some(async {
        let op=bays::parse(call,destination)?;
        let value=apply(c,&f,op).await?;
        Ok(if matches!(call.method,"MultiAdd"|"MultiMerge"){Value::None}else{value})
    }.await)
}

impl Rights {
    fn bay(&self,f:&Facility,flag:i32,take:bool,battery:bool)->bool {
        self.allows(f.usage[usize::from(take)]) && if f.type_id==17621 {
            self.division(flag,take)
        }else if battery {flag==0 || flag==infinity_core::consts::FLAG_HI_SLOT_FIRST}
        else {flag==0 && matches!(f.type_id,12237|24646)}
    }
}

pub(crate) async fn capacity(ex:&(impl Executor+?Sized),sde:&Sde,f:&Facility)->Result<(),CallError>{
    if control::effect(sde,f.type_id).is_some(){
        let items=load_items(ex,sde,ItemQuery::Location(f.item_id)).await?;
        return control::magazine(sde,f,&items).map(|_|());
    }
    let limit=sde.types.get(f.type_id).and_then(|t|t.capacity).filter(|n|n.is_finite() && *n>0.).ok_or_else(invalid)?;
    let mut used=0.;
    for i in load_items(ex,sde,ItemQuery::Location(f.item_id)).await? {
        let volume=if f.type_id==17621 {
            require(i.owner_id==f.corp_id && (115..=121).contains(&i.flag_id))?;
            infinity_service::item_volume::item_volume(sde,i.type_id,i.singleton,i.quantity,None)?
        }else{
            require(matches!(f.type_id,12237|24646) && i.flag_id==0 && i.singleton && i.quantity==1)?;
            holds::admission(sde,FLAG_SHIP_HANGAR,i.type_id,true,1)?
        };
        require(volume>0.)?;
        used+=volume;
    }
    require(used<=limit)
}

async fn apply(c:&Client,initial:&Facility,op:Operation)->CallResult {
    let sde=c.sde.clone();let world=c.world.clone();
    let cargo=matches!(op,Operation::Move{..}|Operation::Scoop);
    let removed=matches!(op,Operation::Scoop);
    let ship=c.session.int("shipid").ok_or_else(invalid)?;
    let armed=if cargo {Some(LoadedHolds::arm(&world,&[(initial.system_id,ship)],invalid()).await?)}else{None};
    let _guard=if cargo {Some(world.lock_ship(ship).await)}else{None};
    let sample=Sample::new(c,initial,!removed,false).await?;
    let a=sample.access;
    require(ship==a.ship)?;
    if removed {
        let (pilot,r,_)=world.starbase_position(a.system,ship,a.who.char_id,Some(a.id),None).await.map_err(|_|invalid())?;
        require(space::dist(pilot,a.position)-r-radius(&sde,initial.type_id)?<=2500.)?;
    }
    let battery=control::effect(&sde,initial.type_id).is_some();
    let mut held=if let Some(armed)=armed {Some(LoadedHolds::lock_systems(&world,armed,&[a.system],invalid()).await?)}else{None};
    let _snapshot=if battery && held.is_none(){Some(world.lock_condition_snapshot(a.system).await.map_err(db_err)?)}else{None};
    let writing=matches!(op,Operation::Stack(_)|Operation::Move{..}|Operation::Scoop);
    if battery {control::checkpoint(c,a.system,a.id,writing).await?;}
    let settlement=held.as_mut().map(|h|{let s=h.settlement();h.may_execute();s});
    let prior=if battery && writing && !removed {control::loaded(c,a.system,a.id).await?}else{None};
    let dispatch=world.clone();
    let value=c.db.transaction(|tx,out:&mut Outbox|{
        let (sde,op,settlement)=(sde.clone(),op.clone(),settlement.clone());
        Box::pin(async move {
            let (f,t,rights)=sample.lock(tx).await?;
            let cha=f.type_id==17621;
            let me=a.who.char_id;
            let owner=if cha || battery {f.corp_id}else{me};
            let personal_recovery=sample.recovery && !cha && !battery;
            if removed {
                require(f.phase=="free" && f.tower_id.is_none() && rights.allows(0))?;
            }else{
                require(sample.recovery || f.phase=="online" && f.hp[2]>0. && t.is_some_and(|t|powered(&t)||t.phase=="reinforced"))?;
                require(personal_recovery || rights.allows(f.usage[0]) || rights.allows(f.usage[1]))?;
                if cha {require(rights.same)?;}
            }
            if matches!(op,Operation::Root){return Ok(item_row(&one(tx,&sde,a.id).await?));}
            let contents=load_items(tx,&sde,ItemQuery::Location(a.id)).await?;
            if let Operation::List(flags)=&op {
                let visible=|flag| (personal_recovery && flag==0) || rights.bay(&f,flag,false,battery);
                require(personal_recovery || rights.allows(f.usage[0]))?;
                if let Some(flags)=flags {require(flags.iter().all(|&flag|visible(flag)))?;}
                return Ok(Value::list(contents.iter().filter(|i|i.owner_id==owner && visible(i.flag_id)
                    && flags.as_ref().is_none_or(|v|v.contains(&i.flag_id))).map(item_row)));
            }
            let mut ids=vec![a.id];
            if cargo {ids.push(ship);}
            if let Operation::Move{rows,..}=&op {for row in rows {ids.push(row.id);ids.extend(row.merge);}}
            if battery || matches!(op,Operation::Stack(_)){ids.extend(contents.iter().map(|i|i.item_id));}
            let locks=infinity_service::items::custody::lock_items(tx,&sde,&requests(ids),&[]).await?;
            if let Some(s)=settlement {s.settle_in(tx,out).await?;s.refresh_cargo_on_commit(out);}
            let mut result=Value::None;
            match op {
                Operation::Scoop=>{
                    require(contents.is_empty())?;
                    let old=one(tx,&sde,a.id).await?;
                    require(old.singleton && old.owner_id==f.corp_id && old.location_id==a.system && old.type_id==f.type_id)?;
                    bays::ship_room(tx,&sde,a,&old,1).await?;
                    require(rows::remove(tx,&f).await?)?;
                    require(store::relocate(tx,&old,me,ship,FLAG_CARGO).await?)?;
                    notify(out,&[me],Some(&old),Some(&one(tx,&sde,a.id).await?));
                    return Ok(result);
                }
                Operation::Stack(flag)=>{
                    require((cha || battery) && !sample.recovery)?;
                    let allowed=|n|rights.bay(&f,n,false,battery) && rights.bay(&f,n,true,battery);
                    require(flag.is_none_or(allowed))?;
                    let mut targets=BTreeMap::new();
                    for i in contents.iter().filter(|i|!i.singleton && flag.is_none_or(|n|n==i.flag_id) && allowed(i.flag_id)) {
                        require(i.owner_id==owner && i.binding_owner.is_none())?;
                        let target=targets.entry((i.flag_id,i.type_id)).or_insert(i.item_id);
                        if *target!=i.item_id {
                            let dst=one(tx,&sde,*target).await?;
                            let qty=i.quantity.min(MAX_STACK_QUANTITY-dst.quantity);
                            if qty>0 {merge(tx,out,&[me],i,&dst,qty).await?;}
                            if qty<i.quantity {*target=i.item_id;}
                        }
                    }
                }
                Operation::Move{source,destination,flag,mut rows}=>{
                    require((source==ship || source==a.id) && (destination==ship || destination==a.id) && (source==a.id || destination==a.id))?;
                    require(!sample.recovery || destination==ship)?;
                    rows.sort_by_key(|r|r.id);
                    let hold=if cha || battery {FLAG_CARGO}else{FLAG_SHIP_HANGAR};
                    let mut active=contents.iter().find(|i|i.flag_id==infinity_core::consts::FLAG_HI_SLOT_FIRST).map(|i|i.item_id);
                    for row in rows {
                        let old=one(tx,&sde,row.id).await?;
                        let qty=row.qty.unwrap_or(old.quantity);
                        require(old.location_id==source && old.item_id!=ship && old.binding_owner.is_none() && qty>0 && qty<=old.quantity)?;
                        require(!old.singleton || qty==1 && old.quantity==1)?;
                        if !cha && !battery {require(old.singleton && old.quantity==1 && source!=destination && row.merge.is_none())?;}
                        if source==ship {require(old.owner_id==me && old.flag_id==hold)?;}
                        else {require(old.owner_id==owner && (personal_recovery && old.flag_id==0 || rights.bay(&f,old.flag_id,true,battery)))?;}
                        let loading=battery && destination==a.id && flag==Some(infinity_core::consts::FLAG_HI_SLOT_FIRST);
                        let merge_id=row.merge.or(if loading {active}else{None});
                        let target=if let Some(id)=merge_id {Some(one(tx,&sde,id).await?)}else{None};
                        let (to,bay)=if destination==ship {
                            require(flag.is_none_or(|v|v==hold))?;
                            let add=storage::Addition{type_id:old.type_id,singleton:old.singleton,quantity:qty};
                            storage::check_destination(tx,&sde,me,ship,hold,&[add],storage::Replaced::default(),storage::CapacitySource::Current).await?;
                            (me,hold)
                        }else{
                            let bay=flag.or_else(||target.as_ref().map(|i|i.flag_id)).unwrap_or(if cha {115}else{0});
                            require(rights.bay(&f,bay,false,battery))?;(owner,bay)
                        };
                        if let Some(dst)=target {
                            require(dst.location_id==destination && dst.flag_id==bay && dst.owner_id==to && dst.binding_owner.is_none())?;
                            merge(tx,out,&[me],&old,&dst,qty).await?;
                        }else if qty<old.quantity {
                            let id=stacks::split_stack(tx,&sde,Some(&locks),&old,qty,to,destination,bay,false).await?;
                            notify(out,&[me],Some(&old),Some(&one(tx,&sde,row.id).await?));
                            if loading {active=Some(id);}
                            notify(out,&[me],None,Some(&one(tx,&sde,id).await?));result=Value::Int(id);
                        }else{
                            require(source!=destination || old.flag_id!=bay)?;
                            if loading {active=Some(row.id);}
                            require(store::relocate(tx,&old,to,destination,bay).await?)?;
                            notify(out,&[me],Some(&old),Some(&one(tx,&sde,row.id).await?));
                        }
                    }
                    if destination==a.id {capacity(tx,&sde,&f).await?;}
                }
                _=>return Err(invalid()),
            }
            Ok::<_,CallError>(result)
        })
    },|result,out|async move {dispatch_world(result,out,&dispatch)}).await?;
    if battery && writing && !removed {
        crate::services::dogma::dogma_im::batteries::refresh(c,a.system,a.id,prior).await;
    }
    if let Some(held)=held {held.commit(&world,&[]).await;}
    if removed {
        if let Err(error) = world.project_facility(initial.clone(), true).await {
            tracing::warn!(%error, "facility removal projection failed");
        }
    }
    Ok(value)
}
