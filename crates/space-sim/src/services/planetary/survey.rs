//! clientPlanet.py remote sensing, quoted ECU cycles and resourceController.py diagnostics.
//! Uses skill snapshots, SDE map and cross-owner game.pi_depletions. No nugget layer.
use super::*;
use infinity_service::skills::SkillSnapshot;
use crate::lua::content::planetary::BANDS;
/// SDE remote sensing and planetology skills.
const REMOTE:i32=13279;
const BASIC:i32=2406;
const ADVANCED:i32=2403;
/// appConst.py scan ranges and proximity limits, clientPlanet.py advanced skill multiplier.
const RANGES:[f64;5]=[9.,7.,5.,3.,1.];
const LIMITS:[(usize,usize);5]=[(2,6),(4,10),(6,15),(10,20),(15,30)];
const ADVANCED_WEIGHT:i32=2;
const MAX_JUMPS:usize=1000;

fn reachable(sde:&Sde,start:i64,end:i64)->bool{
    if !(KNOWN_SPACE_SYSTEM_START..WORMHOLE_SYSTEM_START).contains(&start){return false}
    let mut seen=std::collections::HashSet::from([start]);
    let mut queue=std::collections::VecDeque::from([(start,0_usize)]);
    while let Some((system,steps))=queue.pop_front(){
        if steps>=MAX_JUMPS{break}
        for &next in sde.map.jumps(system){
            if next==end{return true}
            if seen.insert(next){queue.push_back((next,steps+1));}
        }
    }
    false
}
fn bands(sde:&Sde,me:Identity,planet:Planet,colonized:bool,skills:&SkillSnapshot)->ResultOf<(usize,usize)>{
    let level=skills.level(REMOTE);
    if level<1{return Err(user_error(MSG_PI_SKILL_REQUIRED_TO_SURVEY_PLANET_RESOURCES,vec![("skill".into(),typed(REMOTE))]))}
    let system=me.system_id.ok_or_else(denied)?;
    if !colonized&&system!=planet.system&&!reachable(sde,system,planet.system){return Err(refuse(MSG_PI_UNABLE_TO_SCAN_WORHOLE_SYSTEM_REMOTELY))}
    let pos=|id|->ResultOf<_>{let row=sde.map.system(id).ok_or_else(invalid)?; Ok((row.x.ok_or_else(invalid)?,row.y.ok_or_else(invalid)?,row.z.ok_or_else(invalid)?))};
    let (x,y,z)=pos(system)?;
    let (a,b,c)=pos(planet.system)?;
    let distance=(x-a).hypot(y-b).hypot(z-c)/random_jump::METERS_PER_LIGHT_YEAR;
    let max=RANGES[RANGES.len().saturating_sub(level as usize)];
    let index=RANGES.iter().rposition(|v|distance<=*v).filter(|_|distance<=max).ok_or_else(||user_error(MSG_PI_SKILL_LEVEL_TO_LOW_FOR_REMOTE_SENSING_DISTANCE,vec![("systemDistance".into(),Value::Float(distance)),("maxScanDistance".into(),Value::Float(max))]))?;
    let (min,max)=LIMITS[index];
    let bonus=skills.level(BASIC)+ADVANCED_WEIGHT*skills.level(ADVANCED);
    Ok((index,max.min(min+bonus as usize)))
}
async fn field(tx:&impl Executor,sde:&Sde,planet:Planet,t:i32,now:i64)->ResultOf<resources::Field>{
    if !sde.planetary.resources.get(&planet.ty).is_some_and(|v|v.contains_key(&t)){return Err(invalid())}
    let rows:Vec<_>=network::segments(tx,planet.id,t).await?.into_iter().map(|r|resources::Pressure{
        program_id:r.program_id,head_id:r.head_id,latitude:r.point.latitude,longitude:r.point.longitude,
        head_radius:r.head_radius,install_time:r.install_time,end_time:r.end_time,
    }).collect();
    Ok(resources::generate(planet.id,t,now,&rows)?)
}
pub(super) async fn program(tx:&impl Executor,sde:&Sde,me:Identity,planet:Planet,skills:&SkillSnapshot,n:&Network,p:&Pin,t:i32,r:f64)->ResultOf<Program>{
    let (_,bands)=bands(sde,me,planet,n.revision>0,skills)?;
    let field=field(tx,sde,planet,t,n.time).await?;
    ecu::quote(sde,n,p,t,r,&field,bands)
}
pub(super) async fn preview(tx:&impl Executor,sde:&Sde,me:Identity,planet:Planet,n:&Network,args:&[Value])->CallResult{
    let [id,resource,heads,r]=args else{return Err(invalid())};
    let skills=infinity_service::skills::snapshot_at(tx,sde,n.owner,n.time).await?;
    let mut p=if matches!(id,Value::Tuple(_)){
        commands::temporary(id,commands::PIN)?;
        let (&type_id,_)=sde.planetary.pins.iter().find(|(_,v)|v.group_id==pi::GROUP_ECU&&v.planet_type_id==planet.ty).ok_or_else(invalid)?;
        Pin{type_id,..Default::default()}
    }else{
        let old=pin(n,wire::positive(id)?)?;
        if kind(sde,old)?!=pi::GROUP_ECU{return Err(refuse(MSG_PIN_DOES_NOT_HAVE_HEADS))}
        Pin{pin_id:old.pin_id,type_id:old.type_id,point:old.point,..Default::default()}
    };
    for row in wire::seq(heads)?{
        let [id,lat,lon]=wire::seq(row)? else{return Err(invalid())};
        let point=wire::point(lat,lon)?;
        if p.pin_id!=0{ecu::check_head(sde,&p,point,planet)?;}
        if p.heads.insert(commands::head_id(id)?,point).is_some(){return Err(refuse(MSG_CANNOT_ADD_HEAD_ALREADY_EXISTS))}
    }
    let g=program(tx,sde,me,planet,&skills,n,&p,wire::ty(resource)?,wire::real(r)?).await?;
    Ok(Value::tuple([Value::Int(g.qty_per_cycle),Value::Int(g.cycle_time),Value::Int((g.expiry_time-g.install_time)/g.cycle_time)]))
}
pub(super) async fn scan(tx:&impl Executor,sde:&Sde,me:Identity,planet:Planet,t:i32,now:i64,layer:Option<&str>)->CallResult{
    let (proximity,count)=if layer.is_none()||layer==Some("player"){
        let skills=infinity_service::skills::snapshot_at(tx,sde,me.char_id,now).await?;
        let colonized=network::colonies(tx,me.char_id).await?.iter().any(|v|v.0==planet.id);
        bands(sde,me,planet,colonized,&skills)?
    }else{(0,BANDS)};
    let field=field(tx,sde,planet,t,now).await?;
    let data=match layer{
        None|Some("current"|"player")=>field.bytes(count)?,
        Some("base")=>resources::generate(planet.id,t,now,&[])?.bytes(count)?,
        Some("depletion")=>field.depletion_bytes(count)?,
        _=>return Err(denied()),
    };
    Ok(keyval([("data",Value::Bytes(data)),("numBands",Value::Int(count as i64)),("proximity",Value::Int(proximity as i64))]))
}
pub(super) async fn report(tx:&impl Executor,sde:&Sde,planet:Planet,now:i64,point:Option<Point>)->CallResult{
    let (mut quality,mut base,mut final_values,mut depletion)=(vec![],vec![],vec![],vec![]);
    if let Some(types)=sde.planetary.resources.get(&planet.ty){
        for &t in types.keys(){
            let f=field(tx,sde,planet,t,now).await?;
            quality.push((int(t),Value::Float(f.quality())));
            if let Some(a)=point{
                let raw=resources::generate(planet.id,t,now,&[])?.sample(a.latitude,a.longitude);
                let value=f.sample(a.latitude,a.longitude);
                base.push((int(t),Value::Float(raw)));
                final_values.push((int(t),Value::Float(value)));
                depletion.push((int(t),Value::Float(raw-value)));
            }
        }
    }
    if point.is_none(){return Ok(Value::Dict(quality))}
    Ok(Value::dict([("base",Value::Dict(base.clone())),("quality",Value::Dict(quality)),("deplete",Value::Dict(depletion)),("final",Value::Dict(final_values)),("raw",Value::Dict(base))]))
}
