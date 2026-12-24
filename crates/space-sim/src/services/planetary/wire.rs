//! Strict argument decoding and planetSvc.py / colonyData.py projections.
//! Uses loaded game.pi_* rows and resident planet data; no owner state on public pins.
use super::*;
use std::f64::consts::{PI,TAU};

pub(super) fn number(v:&Value)->ResultOf<i64>{match v {Value::Int(x)=>Ok(*x),_=>Err(invalid())}}
pub(super) fn positive(v:&Value)->ResultOf<i64>{number(v).ok().filter(|&v|v>0).ok_or_else(invalid)}
pub(super) fn ty(v:&Value)->ResultOf<i32>{i32::try_from(positive(v)?).map_err(|_|invalid())}
pub(super) fn seq(v:&Value)->ResultOf<&[Value]>{match v {Value::List(a)|Value::Tuple(a)=>Ok(a),_=>Err(invalid())}}
pub(super) fn real(v:&Value)->ResultOf<f64>{match v {Value::Float(x) if x.is_finite()=>Ok(*x),Value::Int(x)=>Ok(*x as f64),_=>Err(invalid())}}
pub(super) fn point(lat:&Value,lon:&Value)->ResultOf<Point>{
    let (latitude,longitude)=(real(lat)?,real(lon)?);
    if !(0.0..=PI).contains(&latitude)||!(0.0..=TAU).contains(&longitude){return Err(invalid())}
    Ok(Point{latitude,longitude})
}
pub(super) fn goods(v:&Value)->ResultOf<Goods>{
    let Value::Dict(entries)=v else{return Err(invalid())};
    let mut map=Goods::new();
    for (key,val) in entries {if map.insert(ty(key)?,positive(val)?).is_some(){return Err(invalid())}}
    Ok(map)
}
pub(super) fn planet(sde:&Sde,id:i64)->ResultOf<Planet>{
    let bad=||notify_error(INVALID_PLANET);
    let c=sde.map.celestial(id).filter(|c|c.group_id==Some(i64::from(GROUP_PLANET))).ok_or_else(bad)?;
    let radius=c.radius.ok_or_else(bad)?;
    if !(radius>0.0 && radius.is_finite()){return Err(bad())}
    Ok(Planet{id,system:c.solar_system_id.ok_or_else(bad)?,ty:i32::try_from(c.type_id.ok_or_else(bad)?).map_err(|_|bad())?,radius,index:Some(c.celestial_index.ok_or_else(bad)?)})
}
fn optional(v:Option<i64>)->Value{v.map_or(Value::None,Value::Int)}
pub(super) fn summary(p:Planet,count:i64)->Value{
    keyval([("solarSystemID",Value::Int(p.system)),("planetID",Value::Int(p.id)),("typeID",int(p.ty)),("numberOfPins",Value::Int(count)),("celestialIndex",optional(p.index))])
}
pub(super) fn public(p:&network::PublicPin,ty:i32)->Value{
    keyval([("pinID",Value::Int(p.id)),("ownerID",Value::Int(p.owner)),("typeID",int(ty)),("latitude",Value::Float(p.point.latitude)),("longitude",Value::Float(p.point.longitude))])
}
pub(super) fn info(p:Option<Planet>,n:Option<&Network>,sde:&Sde)->CallResult{
    let mut fields=Vec::new();
    if let Some(p)=p {fields.extend([("solarSystemID",Value::Int(p.system)),("planetTypeID",int(p.ty)),("radius",Value::Float(p.radius)),("celestialIndex",optional(p.index))]);}
    if let Some(n)=n {
        let pins=n.pins.values().map(|p|private(sde,n.owner,p)).collect::<Result<Vec<_>,_>>()?;
        let links=Value::list(n.links.iter().map(|(&(a,b),&level)|keyval([("typeID",int(pi::TYPE_LINK)),("endpoint1",Value::Int(a)),("endpoint2",Value::Int(b)),("level",Value::Int(level))])));
        let routes=Value::list(n.routes.values().map(|r|keyval([("routeID",Value::Int(r.route_id)),("charID",Value::Int(n.owner)),("path",Value::list(r.path.iter().copied().map(Value::Int))),("commodityTypeID",int(r.commodity_type_id)),("commodityQuantity",Value::Int(r.quantity))])));
        fields.extend([("level",Value::Int(n.level)),("pins",Value::List(pins)),("links",links),("routes",routes),("currentSimTime",Value::Int(n.time))]);
    }
    Ok(keyval(fields))
}
fn private(sde:&Sde,owner:i64,p:&Pin)->CallResult{
    let mut fields=vec![("id",Value::Int(p.pin_id)),("typeID",int(p.type_id)),("ownerID",Value::Int(owner)),
        ("latitude",Value::Float(p.point.latitude)),("longitude",Value::Float(p.point.longitude)),("lastRunTime",optional(p.last_run_time)),
        ("state",Value::Int(i64::from(p.active))),("contents",Value::Dict(p.contents.iter().map(|(&t,&q)|(int(t),Value::Int(q))).collect()))];
    match kind(sde,p)? {
        pi::GROUP_COMMAND_CENTER|pi::GROUP_SPACEPORT=>fields.push(("lastLaunchTime",optional(p.last_launch_time))),
        pi::GROUP_PROCESSOR=>fields.extend([("schematicID",p.schematic_id.map_or(Value::None,int)),("hasReceivedInputs",Value::Bool(p.has_received_inputs)),("receivedInputsLastCycle",Value::Bool(p.received_inputs_last_cycle))]),
        pi::GROUP_ECU=>{
            let g=p.program;
            fields.extend([("cycleTime",optional(g.map(|g|g.cycle_time))),("programType",g.map_or(Value::None,|g|int(g.resource_type_id))),
                ("qtyPerCycle",optional(g.map(|g|g.qty_per_cycle))),("expiryTime",optional(g.map(|g|g.expiry_time))),("installTime",optional(g.map(|g|g.install_time))),
                ("headRadius",g.map_or(Value::None,|g|Value::Float(g.head_radius))),
                ("heads",Value::list(p.heads.iter().map(|(&h,a)|Value::tuple([int(h),Value::Float(a.latitude),Value::Float(a.longitude)]))))]);
        }
        _=>{}
    }
    Ok(keyval(fields))
}
