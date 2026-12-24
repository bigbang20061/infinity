//! Power, CPU and shared bandwidth from planetCommon.py, baseLink.py and baseRoute.py.
//! Uses resident SDE and the locked graph. No expedited bandwidth reservation.
use super::*;
use infinity_core::consts::dogma::{ATTR_CPU_LOAD,ATTR_POWER_LOAD};
/// planetCommon.py level supply and cumulative costs. Base supply comes from the CC type.
const UPGRADES:[(f64,f64,i64);5]=[(7057.,9000.,580000),(12136.,12000.,1510000),(17215.,15000.,2710000),(21315.,17000.,4210000),(25415.,19000.,6310000)];
/// planetCommon.py maximum link level and five intermediate waypoints.
pub(super) const MAX_LEVEL:i64=10;
const MAX_PATH:usize=7;
/// Dogma load coefficients, exponents and ECU head costs.
const BANDWIDTH:i32=1631;
const CPU_DISTANCE:i32=1634;
const POWER_DISTANCE:i32=1633;
const CPU_LEVEL:i32=1635;
const POWER_LEVEL:i32=1636;
const HEAD_CPU:i32=1690;
const HEAD_POWER:i32=1691;
/// baseLink.py meters per kilometre.
const KM:f64=1000.0;

pub(super) fn edge(a:i64,b:i64)->(i64,i64){(a.min(b),a.max(b))}
fn upgrade(level:i64)->ResultOf<(f64,f64,i64)>{
    if level<1{return Err(invalid())}
    UPGRADES.get((level-1) as usize).copied().ok_or_else(invalid)
}
pub(super) fn cost(level:i64)->ResultOf<i64>{if level==0{Ok(0)}else{Ok(upgrade(level)?.2)}}
pub(super) fn budget(sde:&Sde,n:&Network,planet:Planet,ty:i32)->ResultOf<()>{
    let (mut cpu,mut power)=(0.0,0.0);
    let mut supply=None;
    for p in n.pins.values(){
        let def=sde.planetary.pins.get(&p.type_id).ok_or_else(invalid)?;
        if p.is_cc{
            supply=Some(if n.level==0{(def.cpu,def.power)}else{let (c,w,_)=upgrade(n.level)?;(c,w)});
        }else{
            cpu+=def.cpu; power+=def.power;
            if !p.heads.is_empty(){
                cpu+=attr(sde,p.type_id,HEAD_CPU)?*p.heads.len() as f64;
                power+=attr(sde,p.type_id,HEAD_POWER)?*p.heads.len() as f64;
            }
        }
    }
    let (c,w)=supply.ok_or_else(||refuse(MSG_CANNOT_MANAGE_PLANET_WITHOUT_COMMAND_CENTER))?;
    let link=|key|attr(sde,pi::TYPE_LINK,key);
    for (&(a,b),&level) in &n.links{
        let length=ecu::angle(pin(n,a)?.point,pin(n,b)?.point)*planet.radius/KM;
        let base=(1+level) as f64;
        cpu+=link(ATTR_CPU_LOAD)?+(link(CPU_DISTANCE)?*length*base.powf(link(CPU_LEVEL)?)).ceil();
        power+=link(ATTR_POWER_LOAD)?+(link(POWER_DISTANCE)?*length*base.powf(link(POWER_LEVEL)?)).ceil();
    }
    if !cpu.is_finite()||cpu>c{return Err(type_error(MSG_CANNOT_ADD_TO_COLONY_CPU_USAGE_EXCEEDED,ty))}
    if !power.is_finite()||power>w{return Err(type_error(MSG_CANNOT_ADD_TO_COLONY_POWER_USAGE_EXCEEDED,ty))}
    Ok(())
}
fn bandwidth(sde:&Sde,n:&Network,key:(i64,i64))->ResultOf<f64>{
    let level=n.links.get(&key).ok_or_else(||refuse(MSG_ROUTE_FAILED_VALIDATION_LINK_DOES_NOT_EXIST))?;
    let bw=attr(sde,pi::TYPE_LINK,BANDWIDTH)?*(*level as f64).exp2();
    if !bw.is_finite()||bw<=0.0{return Err(refuse(MSG_ROUTE_FAILED_VALIDATION_NO_BANDWIDTH_AVAILABLE))}
    Ok(bw)
}
pub(super) fn path(sde:&Sde,n:&Network,ids:&[i64])->ResultOf<f64>{
    if ids.len()<2{return Err(refuse(MSG_CREATE_ROUTE_TOO_SHORT))}
    let mut seen=BTreeSet::new();
    for id in ids{
        if !n.pins.contains_key(id){return Err(refuse(MSG_ROUTE_FAILED_VALIDATION_PIN_DOES_NOT_EXIST))}
        if !seen.insert(*id){return Err(invalid())}
    }
    ids.windows(2).try_fold(f64::INFINITY,|v,w|Ok(v.min(bandwidth(sde,n,edge(w[0],w[1]))?)))
}
pub(super) fn routes(sde:&Sde,n:&Network)->ResultOf<()>{
    let mut used=BTreeMap::<(i64,i64),f64>::new();
    let mut supplied=BTreeMap::<(i64,i32),i64>::new();
    for r in n.routes.values(){
        if r.path.len()>MAX_PATH{return Err(refuse(MSG_CANNOT_ROUTE_TOO_MANY_WAYPOINTS))}
        path(sde,n,&r.path)?;
        let a=pin(n,r.path[0])?;
        let b=pin(n,r.path[r.path.len()-1])?;
        let t=r.commodity_type_id;
        if storage(sde,a)&&kind(sde,b)?!=pi::GROUP_PROCESSOR{return Err(refuse(MSG_CANNOT_ROUTE_STORAGE_MUST_GO_TO_CONSUMER))}
        if !storage(sde,b){
            if kind(sde,b)?!=pi::GROUP_PROCESSOR{return Err(refuse(MSG_CANNOT_ROUTE_DESTINATION_WILL_NOT_ACCEPT))}
            if !inventory::recipe(sde,b).is_ok_and(|r|r.inputs.contains_key(&t)){return Err(type_error(MSG_CREATE_ROUTE_DESTINATION_CANNOT_ACCEPT_COMMODITY,t))}
        }
        let cycle=if storage(sde,a){simulation::cycle(sde,b)?}else{
            let max=if let Some(g)=a.program.filter(|g|g.resource_type_id==t){ecu::max_output(sde,a.type_id,g)?}else{
                inventory::recipe(sde,a).ok().and_then(|r|r.outputs.get(&t)).copied().ok_or_else(||type_error(MSG_CREATE_ROUTE_COMMODITY_NOT_PRODUCED,t))?
            };
            let q=supplied.entry((a.pin_id,t)).or_default();
            *q=q.checked_add(r.quantity).ok_or_else(invalid)?;
            if *q>max{return Err(type_error(MSG_CREATE_ROUTE_COMMODITY_PRODUCTION_TOO_SMALL,t))}
            simulation::cycle(sde,a)?
        };
        let v=inventory::unit(sde,t)?.checked_mul(r.quantity).ok_or_else(invalid)?;
        let rate=inventory::meters(v)*FILETIME_HOUR as f64/cycle as f64;
        for pair in r.path.windows(2){
            let key=edge(pair[0],pair[1]);
            let total=used.entry(key).or_default();
            *total+=rate;
            if *total>bandwidth(sde,n,key)?{return Err(refuse(MSG_ROUTE_FAILED_VALIDATION_CANNOT_ROUTE_COMMODITIES))}
        }
    }
    Ok(())
}
