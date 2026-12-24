//! ECU geometry, interference and yield from baseColony.py and entities/ecuPin.py.
//! Reads resident dogma and quantized SH. Program output is locked, not resampled per cycle.
use super::*;
use std::f64::consts::PI;
/// planetCommon.py head constraints and duration curve.
pub(super) const HEADS:i32=10;
const MIN:f64=0.01;
const MAX:f64=0.05;
const SPAN:f64=335.0;
const STEP:f64=25.0;
const BASE_HOURS:f64=0.25;
/// ecuPin.py bar width, phase and frequencies.
const BAR:f64=900.0;
const PHASE:f64=0.7;
const SLOW:f64=12.0;
const MEDIUM:f64=5.0;
const FAST:f64=2.0;
const WAVES:f64=3.0;
/// Dogma ECU parameters.
const DECAY:i32=1683;
const VOLUME:i32=1684;
const OVERLAP:i32=1685;
const NOISE:i32=1687;
const INFLUENCE:i32=1689;

pub(super) fn angle(a:Point,b:Point)->f64{
    (a.latitude.cos()*b.latitude.cos()+a.latitude.sin()*b.latitude.sin()*(a.longitude-b.longitude).cos()).clamp(-1.0,1.0).acos()
}
pub(super) fn check_head(sde:&Sde,p:&Pin,point:Point,planet:Planet)->ResultOf<()>{
    let limit=attr(sde,p.type_id,INFLUENCE)?;
    if angle(p.point,point)>limit{return Err(user_error(MSG_CANNOT_PLACE_HEAD_TOO_FAR_AWAY,vec![("maxDist".into(),Value::Float(limit*planet.radius))]))}
    Ok(())
}
fn overlap(d:f64,r:f64,s:f64)->f64{
    if d>=r+s{return 0.0}
    if d<=(r-s).abs(){return (s/r).min(1.0).powi(2)}
    let segment=|a:f64,b:f64|{
        let x=((a*a+d*d-b*b)/(2.0*a*d)).clamp(-1.0,1.0);
        a*a*(x.acos()-x*(1.0-x*x).sqrt())
    };
    ((segment(r,s)+segment(s,r))/(PI*r*r)).clamp(0.0,1.0)
}
pub(super) fn duration(radius:f64)->ResultOf<(i64,i64)>{
    if !(MIN..=MAX).contains(&radius){return Err(invalid())}
    let length=1.0+(radius-MIN)/(MAX-MIN)*SPAN;
    let hours=BASE_HOURS*((length/STEP).log2().floor()+1.0).max(0.0).exp2();
    Ok((infinity_core::time::filetime_ticks_from_hours(hours).ok_or_else(invalid)?,(length/hours) as i64))
}
fn quantity(q:f64)->ResultOf<i64>{
    if q>=0.0 && q<i64::MAX as f64{Ok(q as i64)}else{Err(invalid())}
}
pub(super) fn quote(sde:&Sde,n:&Network,p:&Pin,resource:i32,r:f64,field:&resources::Field,bands:usize)->ResultOf<Program>{
    let (cycle_time,cycles)=duration(r)?;
    if p.heads.is_empty()||kind(sde,p)?!=pi::GROUP_ECU{return Err(refuse(MSG_PIN_DOES_NOT_HAVE_HEADS))}
    let factor=attr(sde,p.type_id,OVERLAP)?;
    let mut sum=0.0;
    for (&id,&a) in &p.heads{
        let mut sample=field.sample_bands(a.latitude,a.longitude,bands).max(0.0);
        for (&other,&b) in &p.heads{
            if other!=id{sample*=(1.0-factor*overlap(angle(a,b),r,r)).clamp(0.0,1.0);}
        }
        for other in n.pins.values().filter(|v|v.pin_id!=p.pin_id&&v.active){
            if let Some(g) = other.program.filter(|g| g.resource_type_id == resource && g.expiry_time > n.time) {
                for &b in other.heads.values(){sample*=(1.0-2.0*factor*overlap(angle(a,b),r,g.head_radius)).clamp(0.0,1.0);}
            }
        }
        sum+=sample;
    }
    let qty_per_cycle=quantity(sum*attr(sde,p.type_id,VOLUME)?)?;
    let expiry_time=cycle_time.checked_mul(cycles).and_then(|t|n.time.checked_add(t)).ok_or_else(invalid)?;
    Ok(Program{program_id:0,resource_type_id:resource,cycle_time,qty_per_cycle,install_time:n.time,expiry_time,head_radius:r})
}
pub(super) fn max_output(sde:&Sde,ty:i32,g:Program)->ResultOf<i64>{
    let peak=quantity((1.0+attr(sde,ty,NOISE)?)*g.qty_per_cycle as f64)?;
    quantity((peak.checked_mul(g.cycle_time).ok_or_else(invalid)?/FILETIME_SECOND) as f64/BAR)
}
pub(super) fn yield_at(sde:&Sde,ty:i32,g:Program,now:i64)->ResultOf<i64>{
    let elapsed=now.checked_sub(g.install_time).and_then(|d|d.checked_add(FILETIME_SECOND)).ok_or_else(invalid)?;
    let n=(elapsed/g.cycle_time-1).max(0);
    let width=(g.cycle_time/FILETIME_SECOND) as f64/BAR;
    let t=(n as f64+0.5)*width;
    let base=g.qty_per_cycle as f64;
    let phase=base.powf(PHASE);
    let spike=(((phase+t/SLOW).cos()+(phase/FAST+t/MEDIUM).cos()+(t/FAST).cos())/WAVES).max(0.0);
    quantity(width*base/(1.0+t*attr(sde,ty,DECAY)?)*(1.0+attr(sde,ty,NOISE)?*spike))
}
