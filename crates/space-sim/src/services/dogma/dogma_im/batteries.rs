//! godma.py primes the physical POS structure and its one charge sublocation.
//! Never synthesize a fitted module on the controller's ship.
use super::*;
use crate::services::starbases::control::{self,Operator};
use infinity_service::call::{CallError,notify_error};
use infinity_service::items::item_row;

fn invalid()->CallError{notify_error(infinity_core::messages::ship::TARGET_OBO_UNAVAILABLE)}

pub(super) async fn dispatch(c:&Client,call:&Call<'_>,id:i64,effect:Option<i32>)->Option<CallResult>{
    let effect=effect?;
    if !control::is_effect(effect){return None;}
    let system=c.session.int("solarsystemid")?;
    let ty=c.world.with(system,move|s|s.ball(id).map(|b|b.type_id)).await.flatten()?;
    let default=control::effect(&c.sde,ty)?;
    if !call.bound || effect!=default{return Some(Err(invalid()));}
    Some(match (call.method,call.args){
        ("Activate",[_,_,Value::Int(target),Value::Int(repeat)])=>control::activate(c,id,effect,Some(*target),*repeat).await,
        ("Activate",[_,_,Value::Int(target)])=>control::activate(c,id,effect,Some(*target),0).await,
        ("Deactivate",[_,_])=>control::activate(c,id,effect,None,0).await,
        _=>Err(invalid()),
    })
}

pub(in crate::services) async fn rows(c:&Client,system:i64,id:i64,p:Operator)->Result<Vec<Value>,CallError>{
    let root=load_items(&c.db,&c.sde,ItemQuery::Id(id)).await?.into_iter().next().ok_or_else(invalid)?;
    if root.location_id!=system || root.owner_id!=p.corp || !root.singleton || control::effect(&c.sde,root.type_id).is_none(){return Err(invalid());}
    let mut rows=vec![info(item_row(&root),id,type_attributes(&c.sde,root.type_id),online_effect(id,p.character,id))];
    if let Some(item)=control::loaded(c,system,id).await?{
        rows.push(charge_info(&c.sde,id,item.flag_id,item.type_id,item.quantity));
    }
    Ok(rows)
}

pub(in crate::services) async fn refresh(c:&Client,system:i64,id:i64,prior:Option<infinity_storage::dao::items::loading::Item>){
    let Some(p)=c.world.with(system,move|s|s.battery_controller(id)).await.flatten() else{return};
    match rows(c,system,id,p).await {
        Ok(rows)=>{c.world.with(system,move|s|{
            if let Some(old)=prior {s.clear_battery_charge(p,id,old);}
            s.prime_battery(p,id,rows);
        }).await;}
        Err(error)=>tracing::warn!(?error,"battery HUD refresh failed"),
    }
}

pub(super) async fn structure(c:&Client,id:Option<i64>)->CallResult{
    let Some(id)=id.filter(|n|*n>0) else{return Ok(Value::None)};
    let Ok((system,p))=Operator::current(c) else{return Ok(Value::None)};
    let _gate=c.world.lock_condition_snapshot(system).await.map_err(db_err)?;
    if c.world.with(system,move|s|s.controls_battery(p,id)).await!=Some(true){return Ok(Value::None);}
    control::checkpoint(c,system,id,false).await?;
    let mut entries=Vec::new();
    for row in rows(c,system,id,p).await?{
        let key=infinity_service::values::value_field(&row,"itemID").cloned().ok_or_else(invalid)?;
        entries.push((key,row));
    }
    Ok(Value::Dict(entries))
}

pub(super) async fn item(c:&Client,id:i64)->CallResult {
    let Value::Dict(rows)=structure(c,Some(id)).await? else{return Ok(Value::None)};
    Ok(rows.into_iter().next().map_or(Value::None,|(_,v)|v))
}

pub(super) async fn sublocation(c:&Client,key:&Value)->CallResult {
    let Some([Value::Int(id),_,_])=key.items() else{return Ok(Value::None)};
    let Value::Dict(rows)=structure(c,Some(*id)).await? else{return Ok(Value::None)};
    Ok(rows.into_iter().find(|(k,_)|k==key).map_or(Value::None,|(_,v)|v))
}
