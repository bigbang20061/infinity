//! Physical control tower inventories (`invCache`, POSFuelBay, POSStrontiumBay).
//! Every request rechecks live custody, distance and phase. Ship transfers
//! share fitted cargo admission and loaded-hold settlement with ordinary loot.
use super::*;
use crate::services::{combat::loaded::LoadedHolds,inventory::{hold_storage as holds,stacks}};
use infinity_core::consts::{IX_LOCATION_ID,IX_OWNER_ID,IX_FLAG,IX_QUANTITY,IX_STACK_SIZE,IX_SINGLETON,LOCATION_JUNKYARD,MAX_STACK_QUANTITY};
use dao::items::quantities::{self,QuantityChange};
use std::collections::{BTreeMap,BTreeSet};

pub(super) fn requests(ids:impl IntoIterator<Item=i64>)->Vec<LockRequest>{
    ids.into_iter().collect::<BTreeSet<_>>().into_iter().map(|item_id|LockRequest{item_id,strength:LockStrength::Update}).collect()
}
pub(super) fn notify(out:&mut Outbox,recipients:&[i64],old:Option<&Item>,new:Option<&Item>){
    let Some(i)=new.or(old) else{return};
    let gone;
    let current=if let Some(n)=new {n} else {gone=Item{location_id:LOCATION_JUNKYARD,..i.clone()};&gone};
    let mut change=Vec::new();
    if let Some(old)=old {
        for (key,a,b) in [(IX_LOCATION_ID,old.location_id,current.location_id),(IX_OWNER_ID,old.owner_id,current.owner_id),
            (IX_FLAG,i64::from(old.flag_id),i64::from(current.flag_id)),(IX_QUANTITY,old.quantity,current.quantity),
            (IX_STACK_SIZE,old.quantity,current.quantity),(IX_SINGLETON,i64::from(old.singleton),i64::from(current.singleton))] {
            if a!=b {change.push((key,Value::Int(a)));}
        }
    }
    let change=infinity_service::items::item_change_dict(change);
    for &pilot in recipients {out.notify_pilot(pilot,"OnItemChange",vec![item_row(current),change.clone(),Value::None]);}
}

fn available(r:&Tower)->bool {r.moon_id.is_some() && matches!(r.phase.as_str(),"anchored"|"onlining"|"online"|"reinforced")}
pub(crate) async fn bind(c:&mut Client,id:i64)->Result<bool,CallError>{
    let Some(r)=store::get(&c.db,id,false).await? else{return facilities::bind(c,id).await};
    let a=Access::sample(c,&r,true).await?;
    require(available(&r) && corporation::has(&c.db,a.who.char_id,r.corp_id,FUEL).await?)?;
    Ok(true)
}
pub(crate) async fn scoop(c:&mut Client,id:i64)->Option<CallResult>{
    let r=match store::get(&c.db,id,false).await {Ok(Some(r))=>r,Ok(None)=>return facilities::scoop(c,id).await,Err(e)=>return Some(Err(e.into()))};
    Some(async {let a=Access::sample(c,&r,true).await?;apply(c,a,Operation::Scoop).await}.await)
}

#[derive(Clone)]
pub(super) struct Movement {pub id:i64,pub qty:Option<i64>,pub merge:Option<i64>}
#[derive(Clone)]
pub(super) enum Operation {
    Scoop,List(Option<Vec<i32>>),Root,Stack(Option<i32>),
    Move{source:i64,destination:i64,flag:Option<i32>,rows:Vec<Movement>},
}
fn number(v:&Value)->Result<i64,CallError>{match v {Value::Int(i) if *i>0=>Ok(*i),_=>Err(invalid())}}
pub(super) fn flag(v:Option<&Value>)->Result<Option<i32>,CallError>{
    match v {None|Some(Value::None)=>Ok(None),Some(Value::Int(n)) if *n==i64::from(infinity_core::consts::FLAG_HI_SLOT_FIRST)=>Ok(Some(infinity_core::consts::FLAG_HI_SLOT_FIRST)),Some(Value::Int(n @ (0|5|90|115..=122)))=>Ok(Some(*n as i32)),_=>Err(invalid())}
}
pub(super) fn parse(call:&Call<'_>,destination:i64)->Result<Operation,CallError>{
    let opt=call.kwargs.get("flag");
    let first=call.args.first();
    match call.method {
        "GetItem"=>Ok(Operation::Root),
        "List"=>Ok(Operation::List(flag(opt.or(first))?.map(|n|vec![n]))),
        "ListByFlags"=>{
            let values=call.kwargs.get("flags").or(first).and_then(Value::items).ok_or_else(invalid)?;
            let flags=values.iter().map(|v|flag(Some(v))?.ok_or_else(invalid)).collect::<Result<_,_>>()?;
            Ok(Operation::List(Some(flags)))
        }
        "StackAll"=>Ok(Operation::Stack(flag(opt.or(first))?)),
        "Add"|"MultiAdd"|"MultiMerge"=>{
            let [items,source]=call.args else{return Err(invalid())};
            let source=number(source)?;
            let mut rows=Vec::new();
            let qty=match call.kwargs.get("qty").or_else(||call.kwargs.get("quantity")) {
                None|Some(Value::None)=>None,Some(v)=>Some(number(v)?),
            };
            if call.method=="Add" {rows.push(Movement{id:number(items)?,qty,merge:None});}
            else {
                for value in items.items().ok_or_else(invalid)? {
                    rows.push(if call.method=="MultiMerge" {
                        let [id,target,n]=value.items().ok_or_else(invalid)? else{return Err(invalid())};
                        Movement{id:number(id)?,qty:Some(number(n)?),merge:Some(number(target)?)}
                    }else{Movement{id:number(value)?,qty,merge:None}});
                }
            }
            require(!rows.is_empty() && rows.iter().map(|r|r.id).collect::<BTreeSet<_>>().len()==rows.len())?;
            Ok(Operation::Move{source,destination,flag:flag(opt)?,rows})
        }
        _=>Err(invalid()),
    }
}

pub(crate) async fn inventory(c:&mut Client,call:&Call<'_>,destination:i64)->Option<CallResult>{
    let r=match store::get(&c.db,destination,false).await {
        Err(e)=>return Some(Err(e.into())),Ok(Some(r))=>r,
        Ok(None)=>{
            if !matches!(call.method,"Add"|"MultiAdd"|"MultiMerge"){return facilities::inventory(c,call,destination).await;}
            let source=call.args.get(1)?.as_int()?;
            match store::get(&c.db,source,false).await {
                Err(e)=>return Some(Err(e.into())),Ok(Some(r))=>r,Ok(None)=>return facilities::inventory(c,call,destination).await,
            }
        }
    };
    Some(async {
        let a=Access::sample(c,&r,true).await?;
        let op=parse(call,destination)?;
        let value=apply(c,a,op).await?;
        Ok(if matches!(call.method,"MultiAdd"|"MultiMerge"){Value::None}else{value})
    }.await)
}

async fn apply(c:&Client,a:Access,op:Operation)->CallResult{
    let world=c.world.clone();let sde=c.sde.clone();
    let cargo=matches!(op,Operation::Scoop|Operation::Move{..});
    let armed=if cargo {Some(LoadedHolds::arm(&world,&[(a.system,a.ship)],invalid()).await?)}else{None};
    let _guard=if cargo {Some(world.lock_ship(a.ship).await)}else{None};
    let mut held=if let Some(armed)=armed {Some(LoadedHolds::lock(&world,armed,invalid()).await?)}else{None};
    let settlement=held.as_mut().map(|h|{let settlement=h.settlement();h.may_execute();settlement});
    let dispatch=world.clone();
    let removed=matches!(op,Operation::Scoop);
    let (result,projection)=c.db.transaction(|tx,out:&mut Outbox|{
        let (sde,op,settlement)=(sde.clone(),op.clone(),settlement.clone());
        Box::pin(async move {
            let mut r=a.lock(tx,if removed {CONFIG}else{FUEL}).await?;
            let mut settings=Settings::load(&r)?;
            let due=fuel::settle(tx,out,&sde,&mut r,&mut settings,now_ms()).await?;
            require(if removed {r.phase=="free" && r.moon_id.is_none()}else{available(&r)})?;
            let contents=load_items(tx,&sde,ItemQuery::Location(a.id)).await?;
            let read=match &op {
                Operation::Root=>Some(item_row(&one(tx,&sde,a.id).await?)),
                Operation::List(flags)=>Some(Value::list(contents.iter().filter(|i|flags.as_ref().is_none_or(|f|f.contains(&i.flag_id))).map(item_row))),
                _=>None,
            };
            if let Some(value)=read {
                return Ok((value,if due {Some(save(tx,&mut r,&mut settings).await?)}else{None}));
            }
            let mut ids=vec![a.id];
            ids.extend(contents.iter().map(|i|i.item_id));
            if cargo {ids.push(a.ship);}
            if let Operation::Move{rows,..}=&op {for row in rows {ids.push(row.id);ids.extend(row.merge);}}
            let locks=infinity_service::items::custody::lock_items(tx,&sde,&requests(ids),&[]).await?;
            if let Some(settlement)=settlement {settlement.settle_in(tx,out).await?;settlement.refresh_cargo_on_commit(out);}
            let recipients=audience(tx,r.corp_id).await?;
            let mut result=Value::None;
            match op {
                Operation::Scoop=>{
                    require(dao::items::loading::load_items(tx,ItemQuery::Location(a.id)).await?.is_empty())?;
                    let old=one(tx,&sde,a.id).await?;
                    require(old.singleton && old.owner_id==r.corp_id && old.location_id==r.system_id && old.type_id==r.type_id)?;
                    ship_room(tx,&sde,a,&old,1).await?;
                    require(store::remove(tx,&r).await?)?;
                    require(store::relocate(tx,&old,a.who.char_id,a.ship,FLAG_CARGO).await?)?;
                    notify(out,&recipients,Some(&old),Some(&one(tx,&sde,a.id).await?));
                    return Ok((result,Some(Change(snapshot(&r)?,vec![]))));
                }
                Operation::Stack(flag)=>{
                    require(r.phase!="reinforced" || flag==Some(0))?;
                    let mut targets=BTreeMap::new();
                    for i in contents.iter().filter(|i|flag.is_none_or(|f|i.flag_id==f)) {
                        require(i.owner_id==r.corp_id)?;
                        let target=targets.entry((i.flag_id,i.type_id)).or_insert(i.item_id);
                        if *target!=i.item_id {
                            let dst=one(tx,&sde,*target).await?;
                            let qty=i.quantity.min(MAX_STACK_QUANTITY-dst.quantity);
                            if qty>0 {merge(tx,out,&recipients,i,&dst,qty).await?;}
                            if qty<i.quantity {*target=i.item_id;}
                        }
                    }
                }
                Operation::Move{source,destination,flag,rows}=>{
                    require((source==a.ship || source==a.id) && (destination==a.ship || destination==a.id) && (source==a.id || destination==a.id))?;
                    for row in rows {
                        let old=one(tx,&sde,row.id).await?;
                        let qty=row.qty.unwrap_or(old.quantity);
                        require(old.location_id==source && !old.singleton && old.binding_owner.is_none() && qty>0 && qty<=old.quantity)?;
                        require(if source==a.ship {old.owner_id==a.who.char_id && old.flag_id==FLAG_CARGO}else{old.owner_id==r.corp_id})?;
                        let target=if let Some(id)=row.merge {Some(one(tx,&sde,id).await?)}else{None};
                        let (owner,bay)=if destination==a.ship {
                            require(flag.is_none_or(|f|f==FLAG_CARGO))?;
                            ship_room(tx,&sde,a,&old,qty).await?;(a.who.char_id,FLAG_CARGO)
                        }else{
                            let bay=flag.or_else(||target.as_ref().map(|i|i.flag_id)).unwrap_or(if source==a.id {old.flag_id}else{0});
                            let spec=sde.starbases.deployable(r.type_id).ok_or_else(invalid)?;
                            require(accepts(spec,bay,old.type_id) && (source!=a.id || old.flag_id==bay))?;
                            (r.corp_id,bay)
                        };
                        require(r.phase!="reinforced" || (old.flag_id!=SECONDARY && bay!=SECONDARY))?;
                        if let Some(dst)=target {
                            require(dst.location_id==destination && dst.flag_id==bay && dst.owner_id==owner)?;
                            merge(tx,out,&recipients,&old,&dst,qty).await?;
                        }else if qty<old.quantity {
                            let id=stacks::split_stack(tx,&sde,Some(&locks),&old,qty,owner,destination,bay,false).await?;
                            notify(out,&recipients,Some(&old),Some(&one(tx,&sde,row.id).await?));
                            notify(out,&recipients,None,Some(&one(tx,&sde,id).await?));result=Value::Int(id);
                        }else{
                            require(source!=destination && store::relocate(tx,&old,owner,destination,bay).await?)?;
                            notify(out,&recipients,Some(&old),Some(&one(tx,&sde,row.id).await?));
                        }
                    }
                }
                _=>return Err(invalid()),
            }
            let items=load_items(tx,&sde,ItemQuery::Location(a.id)).await?;
            let spec=sde.starbases.deployable(r.type_id).ok_or_else(invalid)?;
            for (flag,capacity) in [(0,spec.fuel_capacity),(SECONDARY,spec.strontium_capacity)] {
                let mut used=0.0;
                for i in items.iter().filter(|i|i.flag_id==flag){
                    let volume=infinity_service::item_volume::item_volume(&sde,i.type_id,i.singleton,i.quantity,None)?;
                    require(volume>0.0)?;used+=volume;
                }
                require(used<=capacity)?;
            }
            fuel::after_move(tx,out,&sde,&r,&mut settings,&items,&recipients).await?;
            Ok((result,Some(save(tx,&mut r,&mut settings).await?)))
        })
    },|result,out|async move {dispatch_world(result,out,&dispatch)}).await?;
    if let Some(held)=held {held.commit(&world,&[]).await;}
    if let Some(change)=projection {change.project(&world,removed).await;}
    Ok(result)
}

fn accepts(spec:&Spec,flag:i32,ty:i32)->bool{
    match flag {0=>spec.resources.iter().any(|v|v.purpose==1 && v.type_id==ty),SECONDARY=>ty==16275,_=>false}
}
pub(super) async fn ship_room(ex:&(impl Executor+?Sized),sde:&Arc<Sde>,a:Access,i:&Item,qty:i64)->Result<(),CallError>{
    let add=holds::Addition{type_id:i.type_id,singleton:i.singleton,quantity:qty};
    holds::check_destination(ex,sde,a.who.char_id,a.ship,FLAG_CARGO,&[add],holds::Replaced::default(),holds::CapacitySource::Current).await?;
    Ok(())
}
pub(super) async fn merge(ex:&(impl Executor+?Sized),out:&mut Outbox,recipients:&[i64],src:&Item,dst:&Item,qty:i64)->Result<(),CallError>{
    require(src.item_id!=dst.item_id && src.type_id==dst.type_id && !src.singleton && !dst.singleton && src.binding_owner.is_none() && dst.binding_owner.is_none())?;
    let total=dst.quantity.checked_add(qty).filter(|n|*n<=MAX_STACK_QUANTITY).ok_or_else(invalid)?;
    let left=src.quantity-qty;
    let changes=BTreeMap::from([(src.item_id,QuantityChange::new(src,(left>0).then_some(left))),(dst.item_id,QuantityChange::new(dst,Some(total)))]);
    require(quantities::apply(ex,&changes).await?)?;
    notify(out,recipients,Some(src),(left>0).then_some(&Item{quantity:left,..src.clone()}));
    notify(out,recipients,Some(dst),Some(&Item{quantity:total,..dst.clone()}));
    Ok(())
}
