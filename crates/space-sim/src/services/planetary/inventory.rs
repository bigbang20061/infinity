//! Surface storage and expedited movement (baseColony.py, storagePin.py).
//! Uses resident commodity volumes and game.pi_pin_contents. No customs taxes.
use super::*;
/// PI volumes in the SDE have litre precision (thousandths of a cubic metre).
const SCALE:f64=1000.0;
/// storagePin.py minimum transfer cooldown.
const MIN_TRANSFER:i64=5*FILETIME_MINUTE;

pub(super) fn units(volume:f64)->ResultOf<i64>{
    let v=volume*SCALE;
    if !v.is_finite()||v<1.0||v>=i64::MAX as f64||v.round()!=v{return Err(invalid())}
    Ok(v as i64)
}
pub(super) fn meters(v:i64)->f64 {v as f64/SCALE}
pub(super) fn unit(sde:&Sde,t:i32)->ResultOf<i64>{units(sde.planetary.commodities.get(&t).ok_or_else(invalid)?.volume)}
pub(super) fn volume(sde:&Sde,goods:&Goods)->ResultOf<i64>{
    goods.iter().try_fold(0_i64,|sum,(&t,&q)|{
        if q<=0{return Err(invalid())}
        unit(sde,t)?.checked_mul(q).and_then(|v|sum.checked_add(v)).ok_or_else(invalid)
    })
}
pub(super) fn capacity(sde:&Sde,p:&Pin)->ResultOf<i64>{units(sde.planetary.pins.get(&p.type_id).ok_or_else(invalid)?.capacity)}
pub(super) fn free(sde:&Sde,p:&Pin)->ResultOf<i64>{Ok(capacity(sde,p)?-volume(sde,&p.contents)?)}
pub(super) fn debit(goods:&mut Goods,t:i32,q:i64)->ResultOf<()>{
    let stock=goods.get_mut(&t).filter(|v|q>0&&**v>=q).ok_or_else(invalid)?;
    *stock-=q;
    if *stock==0{goods.remove(&t);}
    Ok(())
}
pub(super) fn credit(goods:&mut Goods,t:i32,q:i64)->ResultOf<()>{
    if q<=0{return Err(invalid())}
    let stock=goods.entry(t).or_default();
    *stock=stock.checked_add(q).ok_or_else(invalid)?;
    Ok(())
}
pub(super) fn recipe<'a>(sde:&'a Sde,p:&Pin)->ResultOf<&'a pi::Schematic>{
    p.schematic_id.and_then(|id|sde.planetary.schematics.get(&id)).ok_or_else(||refuse(MSG_INVALID_SCHEMATIC))
}
fn room(sde:&Sde,p:&Pin,t:i32)->ResultOf<i64>{
    if storage(sde,p){return Ok(free(sde,p)?/unit(sde,t)?)}
    let limit=p.schematic_id.and_then(|id|sde.planetary.schematics.get(&id)).and_then(|r|r.inputs.get(&t)).copied().unwrap_or_default();
    Ok(limit-p.contents.get(&t).copied().unwrap_or_default())
}
pub(super) fn receive(sde:&Sde,p:&mut Pin,t:i32,q:i64)->ResultOf<i64>{
    let moved=room(sde,p,t)?.min(q).max(0);
    if moved>0{
        credit(&mut p.contents,t,moved)?;
        if p.schematic_id.is_some(){p.has_received_inputs=true;}
    }
    Ok(moved)
}

pub(super) fn transfer(sde:&Sde,state:&mut surface::Surface<'_>,path:&[i64],goods:&Goods)->CallResult{
    let n=&mut state.current;
    if goods.is_empty(){return Err(refuse(MSG_CREATE_ROUTE_WITHOUT_COMMODITIES))}
    let bandwidth=topology::path(sde,n,path)?;
    let src=path[0];
    let dst=path[path.len()-1];
    let source=pin(n,src)?;
    if !storage(sde,source){return Err(refuse(MSG_ROUTE_FAILED_VALIDATION_EXPEDITED_SOURCE_NOT_STORAGE))}
    if source.last_run_time.is_some_and(|t|t>n.time){return Err(refuse(MSG_ROUTE_FAILED_VALIDATION_EXPEDITED_SOURCE_NOT_READY))}
    let dest=pin(n,dst)?;
    let mut actual=Goods::new();
    for (&t,&q) in goods{
        let have=source.contents.get(&t).ok_or_else(||type_error(MSG_ROUTE_FAILED_VALIDATION_EXPEDITED_SOURCE_LACKS_COMMODITY,t))?;
        if *have<q{return Err(user_error(MSG_ROUTE_FAILED_VALIDATION_EXPEDITED_SOURCE_LACKS_COMMODITY_QTY,vec![("typeName".into(),typed(t)),("qty".into(),Value::Int(q))]))}
        let moved=q.min(room(sde,dest,t)?);
        if moved<=0{return Err(type_error(MSG_ROUTE_FAILED_VALIDATION_EXPEDITED_DESTINATION_CANNOT_ACCEPT,t))}
        actual.insert(t,moved);
    }
    let total=volume(sde,&actual)?;
    // If individually admissible maxima cannot coexist, the client's dict order matters.
    if storage(sde,dest)&&total>free(sde,dest)?{return Err(notify_error(INSUFFICIENT_CAPACITY))}
    let ticks=(meters(total)/bandwidth*FILETIME_HOUR as f64).ceil();
    if !ticks.is_finite()||ticks>=i64::MAX as f64{return Err(invalid())}
    let ready=n.time.checked_add((ticks as i64).max(MIN_TRANSFER)).ok_or_else(invalid)?;
    let port=kind(sde,dest)?==pi::GROUP_SPACEPORT;
    for (&t,&q) in &actual {debit(&mut pin_mut(n,src)?.contents,t,q)?;}
    pin_mut(n,src)?.last_run_time=Some(ready);
    if port {
        state.apply_spaceport_delta(dst,&actual,&Goods::new())?;
    }else{
        for (&t,&q) in &actual {
            if receive(sde,pin_mut(n,dst)?,t,q)?!=q{return Err(invalid())}
        }
        simulation::stimulate(sde,n,dst)?;
    }
    Ok(Value::tuple([Value::Int(state.current.time),Value::Int(ready)]))
}
