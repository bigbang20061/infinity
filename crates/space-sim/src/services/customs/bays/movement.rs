//! invInventory Add/MultiAdd/MultiMerge/StackAll at customs roots. Settlement
//! drains actor-owned quantities before reading either end of a move.
use super::*;
use crate::services::{combat::loaded::{LoadedHolds,Settlement},inventory::hold_storage::{self,Addition,CapacitySource,Replaced}};
use infinity_storage::dao::items::parent_locks::{self,LockRequest,LockStrength};
use std::{collections::BTreeSet,sync::Arc};

/// celestialCheckers.py surface distance and gantry dogma 715.
const CUSTOMS_RANGE:f64=2500.;
const GANTRY_RANGE:f64=3000.;
struct Op {source:i64,target:Option<i64>,qty:Option<i64>}
struct Plan {from:i64,to:i64,flag:Option<i32>,single:bool,ops:Vec<Op>}
fn positive(v:&Value)->ResultOf<i64>{match v{Value::Int(n) if *n>0=>Ok(*n),_=>Err(bad())}}
fn decode(call:&Call<'_>,from:i64,to:i64)->ResultOf<Plan>{
    let flag=match call.kwargs.get("flag").or_else(||if call.method=="StackAll"{call.args.first()}else{None}){
        None|Some(Value::None)=>None,
        Some(v)=>Some(i32::try_from(positive(v)?).map_err(|_|bad())?),
    };
    let single=call.method=="Add";
    let mut ops=Vec::new();
    if call.method!="StackAll" {
        let [items,root]=call.args else{return Err(bad())};
        if positive(root)?!=from{return Err(bad())}
        if single {
            let qty=match call.kwargs.get("qty").or_else(||call.kwargs.get("quantity")){
                None|Some(Value::None)=>None,Some(v)=>Some(positive(v)?),
            };
            ops.push(Op{source:positive(items)?,target:None,qty});
        }else{
            for v in items.items().ok_or_else(bad)? {
                if call.method=="MultiMerge" {
                    let [s,t,q]=v.items().ok_or_else(bad)? else{return Err(bad())};
                    ops.push(Op{source:positive(s)?,target:Some(positive(t)?),qty:Some(positive(q)?)});
                }else{ops.push(Op{source:positive(v)?,target:None,qty:None});}
            }
        }
        if ops.is_empty(){return Err(bad())}
    }
    let sources=ops.iter().map(|op|op.source).collect::<BTreeSet<_>>();
    if sources.len()!=ops.len() || ops.iter().any(|op|op.target.is_some_and(|id|sources.contains(&id))){return Err(bad())}
    Ok(Plan{from,to,flag,single,ops})
}
fn cargo(flag:i32)->bool {
    matches!(flag,FLAG_CARGO|FLAG_SPECIALIZED_PLANETARY_COMMODITIES_HOLD|FLAG_COLONY_RESOURCES_HOLD)
}
fn within(kind:i32,distance:f64)->bool {
    distance<if kind==GANTRY{GANTRY_RANGE}else{CUSTOMS_RANGE}
}
pub(super) async fn run(c:&mut Client,call:&Call<'_>,o:Endpoint,from:i64,to:i64)->CallResult{
    let me=Identity::from_session(&c.session);
    let ship=me.ship_id.filter(|_|me.station_id.is_none()&&me.system_id==Some(o.system_id)).ok_or_else(bad)?;
    if ![from,to].into_iter().all(|id|id==ship||id==o.item_id){return Err(bad())}
    let plan=Arc::new(decode(call,from,to)?);
    let world=c.world.clone();
    let db=c.db.clone();
    let sde=c.sde.clone();
    let _guard=world.lock_ship(ship).await;
    let armed=LoadedHolds::arm(&world,&[(o.system_id,ship)],bad()).await?;
    let mut holds=LoadedHolds::lock(&world,armed,bad()).await?;
    let near=world.with(o.system_id,move|s|{
        if o.kind==Kind::Skyhook {
            return s.skyhook_pi_access(me.char_id,ship,o.item_id,Some(CUSTOMS_RANGE))
        }
        s.pilot_ball(me.char_id).is_some_and(|b|b.id==ship) &&
            s.customs_distance(ship,o.item_id).is_some_and(|d|within(o.type_id,d))
    }).await;
    if near!=Some(true){return holds.finish(&db,&world,Err(bad()),&[]).await}
    holds.may_execute();
    let settlement=holds.settlement();
    let result=db.transaction(move|tx,out:&mut Outbox|{
        let (sde,plan,settle)=(sde.clone(),plan.clone(),settlement.clone());
        Box::pin(async move {execute(tx,out,&sde,me,ship,o,&plan,&settle).await})
    },move|value,out:Outbox|async move{dispatch_client(value,out,c)}).await;
    holds.finish(&db,&world,result,&[]).await
}
async fn execute(tx:&impl Executor,out:&mut Outbox,sde:&Arc<Sde>,me:Identity,ship:i64,expected:Endpoint,plan:&Plan,settle:&Settlement)->CallResult{
    if !characters::ship::lock_location(tx,me.char_id,None,ship,None,expected.system_id).await?{return Err(bad())}
    let o=expected.locked(tx,me).await?;
    if plan.to==o.item_id && o.type_id!=GANTRY && exchange::tax_rate(tx,sde,&o,me.char_id).await?.is_none(){
        return Err(exchange::denied(&o))
    }
    settle.lock_roots_in(tx).await?;
    settle.settle_in(tx,out).await?;
    let mut bay=Bay::load(tx,sde,&o,me.char_id).await?;
    if plan.to==o.item_id && plan.flag.is_some_and(|f|f!=bay.flag){return Err(bad())}
    if plan.ops.is_empty(){
        let mut first=BTreeMap::new();
        for (&id,row) in &bay.rows {
            let target=*first.entry(row.type_id).or_insert(id);
            if target!=id {
                let total=bay.changed.entry(target).or_insert(bay.rows[&target].quantity);
                *total=total.checked_add(row.quantity).ok_or_else(bad)?;
                bay.changed.insert(id,0);
            }
        }
        bay.commit(tx,out,sde,&Goods::new()).await?;
        return Ok(Value::None)
    }
    let ship_ids=plan.ops.iter().filter_map(|op|if plan.from==ship{Some(op.source)}else if plan.to==ship{op.target}else{None})
        .collect::<BTreeSet<_>>().into_iter().collect::<Vec<_>>();
    let requests=std::iter::once(ship).chain(ship_ids.iter().copied())
        .map(|item_id|LockRequest{item_id,strength:LockStrength::Update}).collect::<Vec<_>>();
    let locks=parent_locks::lock(tx,&[ship],&requests).await?;
    if !locks.row(ship).is_some_and(|h|h.owner_id==me.char_id && h.location_id==o.system_id){return Err(bad())}
    let mut ship_rows=BTreeMap::new();
    if !ship_ids.is_empty(){
        for row in load_items(tx,sde,ItemQuery::Ids(&ship_ids)).await? {
            if row.location_id!=ship||row.owner_id!=me.char_id||!cargo(row.flag_id)||!commodity(sde,&row){return Err(bad())}
            ship_rows.insert(row.item_id,row);
        }
    }
    let lookup=|id:&i64|bay.rows.get(id).or_else(||ship_rows.get(id));
    let mut changes=BTreeMap::new();
    let mut additions:BTreeMap<i32,Vec<Addition>>=BTreeMap::new();
    let mut splits=Vec::new();
    let mut whole=Vec::new();
    let mut extra=Goods::new();
    for op in &plan.ops {
        let src=lookup(&op.source).filter(|r|r.location_id==plan.from).ok_or_else(bad)?;
        let q=op.qty.unwrap_or(src.quantity);
        if q>src.quantity{return Err(bad())}
        let target=op.target.map(|id|lookup(&id).filter(|r|r.type_id==src.type_id && r.location_id==plan.to).ok_or_else(bad)).transpose()?;
        let flag=if plan.to==ship {plan.flag.or_else(||target.map(|t|t.flag_id)).unwrap_or(FLAG_CARGO)}else{bay.flag};
        if plan.to==ship {
            if !cargo(flag){return Err(bad())}
            additions.entry(flag).or_default().push(Addition{type_id:src.type_id,singleton:false,quantity:q});
        }else{add(&mut extra,src.type_id,q)?;}
        if src.location_id==plan.to && target.is_none() && q==src.quantity{return Err(bad())}
        if target.is_none() && q==src.quantity {
            whole.push((src,flag));
        }else{
            changes.insert(src.item_id,src.quantity-q);
            if let Some(dst)=target {
                if dst.flag_id!=flag{return Err(bad())}
                let count=changes.entry(dst.item_id).or_insert(dst.quantity);
                *count=count.checked_add(q).ok_or_else(bad)?;
            }else{splits.push((src.type_id,flag,q));}
        }
    }
    if plan.to==o.item_id {
        if plan.from==o.item_id {extra.clear();}
        bay.check(sde,&extra)?;
    }
    for (flag,incoming) in additions {
        hold_storage::check_destination(tx,sde,me.char_id,ship,flag,&incoming,Replaced::default(),CapacitySource::Current).await?;
    }
    let viewers=bay.viewers(tx).await?;
    let pilot=[me.char_id];
    let recipients=|root|if root==ship{pilot.as_slice()}else{viewers.as_slice()};
    let owner=if plan.to==ship{me.char_id}else{bay.owner};
    let mut result=Value::None;
    for (id,q) in changes {
        let row=lookup(&id).ok_or_else(bad)?;
        resize(tx,out,recipients(row.location_id),row.clone(),q).await?;
    }
    for (src,flag) in whole {
        if !customs::bays::relocate(tx,src,owner,plan.to,flag).await?{return Err(bad())}
        let mut row=src.clone();
        row.owner_id=owner;
        row.location_id=plan.to;
        row.flag_id=flag;
        if src.owner_id!=owner {removed(out,recipients(src.location_id),src);}
        changed(out,recipients(plan.to),&row,&[(IX_LOCATION_ID,Value::Int(src.location_id)),
            (IX_FLAG,Value::Int(i64::from(src.flag_id))),(IX_OWNER_ID,Value::Int(src.owner_id))]);
        if plan.single{result=Value::Int(src.item_id);}
    }
    for (ty,flag,q) in splits {
        let id=insert(tx,out,sde,recipients(plan.to),owner,plan.to,flag,ty,q).await?;
        if plan.single{result=Value::Int(id);}
    }
    settle.refresh_cargo_on_commit(out);
    Ok(result)
}

#[cfg(test)]
mod tests;
