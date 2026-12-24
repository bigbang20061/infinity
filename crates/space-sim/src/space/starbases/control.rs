//! Resident POS control. Leases, locks and repeats die with this actor;
//! dirty physical stacks survive lease changes until snapshot acknowledgement.
use super::*;
use crate::{services::{combat, starbases::control::{effect, Operator, OPERATOR, LAUNCH}},
    space::{lock_time_ms, system::observers::{BallToken,ObserverToken}}};
use infinity_core::consts::dogma::{ATTR_MAX_TARGET_RANGE, ATTR_SCAN_RESOLUTION,ATTR_SIGNATURE_RADIUS,
    ATTR_RATE_OF_FIRE, ATTR_DAMAGE_MULTIPLIER, ATTR_MAX_RANGE, ATTR_FALLOFF,
    ATTR_MAX_VELOCITY, ATTR_EXPLOSION_DELAY, ATTR_MISSILE_DAMAGE_MULTIPLIER};
use infinity_storage::dao::{items::{loading::Item,quantities::QuantityChange},starbases::control::Debits};

/// SDE Starbase Defense Management, max trained level.
const MANAGEMENT:i32=3373;
const MAX_LEVEL:i32=5;
/// SDE control and distance attributes on facility and parent respectively.
const CONTROLLABLE:i32=1167;
const CONTROL_DISTANCE:i32=1214;
/// SDE missileLaunchDuration, for batteries without a turret speed.
const LAUNCH_DURATION:i32=506;

#[derive(Default)]
pub(super) struct Control {
    leases:std::collections::BTreeMap<i64,Lease>,
    dirty:Debits,
    ready:HashMap<i64,i64>,
}
struct Lease {
    pilot:Operator,
    observer:ObserverToken,
    ship:BallToken,
    version:i64,
    tower:i64,
    lock:Option<Lock>,
    cycle:Option<Cycle>,
}
#[derive(Clone,Copy)]
struct Lock { token:BallToken, due:Option<i64> }
struct Cycle { item:Item, effect:i32, duration:i64, repeats:i64 }
mod cycles;
#[cfg(all(test,feature="tests-space"))] mod tests;

impl System {
    pub(crate) fn battery_access(&self,id:i64,tower:i64)->bool {
        self.starbases.facilities.get(&id).is_some_and(|f|self.facility_online(f,tower))
            && self.ball(id).is_some_and(|b|b.health[2]>0.) && self.inside_force_field_ball(id).is_none()
    }
    fn slots(&self,p:Operator,id:i64,version:i64)->Option<usize>{
        let f=self.starbases.facilities.get(&id)?;
        let tower=f.tower_id?;
        let parent=self.ball(tower)?;
        let session=self.registry.online_session(p.character)?;
        let ship=self.pilot_ball(p.character)?;
        if session.session_id!=p.session || session.corporation_role & OPERATOR==0
            || session.ship_id!=Some(p.ship) || session.corporation_id!=Some(p.corp)
            || session.system_id!=Some(self.system_id()) || session.station_id.is_some()
            || ship.id!=p.ship || ship.corp_id!=p.corp || ship.is_warping() || ship.health[2]<=0.
            || f.corp_id!=p.corp || f.version!=version || parent.health[2]<=0. || !self.battery_access(id,tower){return None;}
        let sde=self.sde()?;
        effect(sde,f.type_id)?;
        let distance=dist(self.sample_position(ship.id)?,parent.pos)-f64::from(ship.radius)-f64::from(parent.radius);
        let range=sde.types.get(parent.type_id)?.attribute(CONTROL_DISTANCE)?;
        if !distance.is_finite() || distance>range || !range.is_finite()
            || sde.types.get(f.type_id)?.attribute(CONTROLLABLE)!=Some(1.) {return None;}
        let level=self.actor_combat.get(&p.ship)?.fit.dogma.nodes().get(&infinity_dogma::Key::Skill(MANAGEMENT))?.level?;
        usize::try_from(level.clamp(0,MAX_LEVEL)).ok()
    }
    fn valid_lease(&self,id:i64,l:&Lease)->bool {
        self.ball_token_current(l.ship) && self.pilot_observer(l.pilot.character)==Some((l.pilot.ship,l.observer))
            && self.slots(l.pilot,id,l.version).is_some_and(|limit|self.starbases.control.leases.range(..id)
                .filter(|(_,other)|other.pilot==l.pilot).count()<limit)
    }
    pub(super) fn check_controllers(&mut self){
        let expired:Vec<_>=self.starbases.control.leases.iter().filter_map(|(&id,l)|(!self.valid_lease(id,l)).then_some(id)).collect();
        for id in expired {self.release_controller(id);}
    }
    pub(crate) fn battery_controller(&self,id:i64)->Option<Operator>{
        let l=self.starbases.control.leases.get(&id)?;
        self.valid_lease(id,l).then_some(l.pilot)
    }
    pub(crate) fn clear_battery_charge(&mut self,p:Operator,id:i64,old:Item){
        if !self.controls_battery(p,id){return;}
        let observer=self.starbases.control.leases[&id].observer;
        let change=combat::quantity_change(p.character,id,old.flag_id,old.type_id,0,old.quantity);
        self.emit_scene_notify(observer,"OnModuleAttributeChanges",vec![change]);
    }
    pub(crate) fn prime_battery(&mut self,p:Operator,id:i64,rows:Vec<Value>){
        if !self.controls_battery(p,id){return;}
        let observer=self.starbases.control.leases[&id].observer;
        for row in rows {self.emit_scene_notify(observer,"OnGodmaPrimeItem",vec![Value::Int(id),row]);}
    }
    pub(crate) fn controls_battery(&self,p:Operator,id:i64)->bool {
        self.starbases.control.leases.get(&id).is_some_and(|l|l.pilot==p && self.valid_lease(id,l))
    }
    pub(crate) fn battery_lease(&mut self,p:Operator,id:i64,version:i64,assume:bool)->Option<Value>{
        self.check_controllers();
        if let Some(l)=self.starbases.control.leases.get(&id){
            if l.pilot!=p || l.version!=version {return None;}
            if !assume {self.release_controller(id);}
            return Some(Value::None);
        }
        if !assume || self.starbases.control.leases.values().filter(|l|l.pilot==p).count()>=self.slots(p,id,version)? {return None;}
        let (ship,observer)=self.pilot_observer(p.character)?;
        if ship!=p.ship{return None;}
        let ship=self.capture_ball(ship)?;
        let tower=self.starbases.facilities.get(&id)?.tower_id?;
        self.starbases.control.leases.insert(id,Lease{pilot:p,ship,observer,version,tower,lock:None,cycle:None});
        self.controller_slim(id,Value::Int(p.character));
        Some(Value::None)
    }
    fn controller_slim(&mut self,id:i64,owner:Value){
        let Some(ball)=self.ball(id) else{return};
        let mut fields=ball.slim.clone();
        if let Some((_,v))=fields.iter_mut().find(|(k,_)|*k=="controllerID"){*v=owner;}
        self.replace_slim(id,fields);
        let slim=self.balls[&id].slim_item();
        self.publish_destiny(id,|stamp|vec![event(stamp,"OnSlimItemChange",vec![Value::Int(id),slim])]);
    }
    pub(super) fn release_tower(&mut self,tower:i64){
        let ids:Vec<_>=self.starbases.control.leases.iter().filter_map(|(&id,l)|(l.tower==tower).then_some(id)).collect();
        for id in ids {self.release_controller(id);}
    }
    pub(super) fn release_controller(&mut self,id:i64){
        if self.starbases.control.leases.contains_key(&id){
            self.drop_obo(id);
            self.starbases.control.leases.remove(&id);
            self.controller_slim(id,Value::None);
        }
    }
    fn obo(&mut self,id:i64,what:&str,target:Option<i64>){
        let observer=self.starbases.control.leases[&id].observer;
        self.emit_scene_notify(observer,"OnTargetOBO",vec![Value::str(what),Value::Int(id),target.map_or(Value::None,Value::Int),Value::None]);
    }
    fn drop_obo(&mut self,id:i64){
        self.end_cycle(id);
        if let Some(lock)=self.starbases.control.leases.get_mut(&id).and_then(|l|l.lock.take()){
            self.obo(id,"lost",Some(lock.token.id()));
            if lock.due.is_some(){self.obo(id,"clear",None);}
        }
    }
    fn contact(&self,id:i64,token:BallToken)->Option<(f64,f64)>{
        let target=token.id();
        let source=self.ball(id)?;
        let b=self.ball(target)?;
        if id==target || !self.ball_token_current(token) || b.is_warping() || b.cloak!=0 || b.health[2]<=0.
            || self.force_field_blocks(id,target) || !(self.actor_combat.contains_key(&target)
                || self.starbases.live.contains_key(&target) || self.starbases.facilities.contains_key(&target)){return None;}
        let sde=self.sde()?;
        let ty=sde.types.get(source.type_id)?;
        let range=dist(source.pos,self.sample_position(target)?)-f64::from(source.radius)-f64::from(b.radius);
        if !range.is_finite() || range>ty.attribute(ATTR_MAX_TARGET_RANGE)? {return None;}
        let signature=b.signature_radius.or_else(||sde.types.get(b.type_id)?.attribute(ATTR_SIGNATURE_RADIUS)).unwrap_or(f64::from(b.radius));
        Some((range,signature))
    }
    pub(crate) fn battery_target(&mut self,p:Operator,id:i64,target:i64,add:bool)->Option<Value>{
        if !self.controls_battery(p,id) || target==p.ship{return None;}
        let current=self.starbases.control.leases.get(&id)?.lock;
        if !add {
            if current.is_some_and(|l|l.token.id()==target){self.drop_obo(id);}
            return Some(Value::None);
        }
        let token=self.capture_ball(target)?;
        let (_,sig)=self.contact(id,token)?;
        if let Some(lock)=current {
            if lock.token!=token{return None;}
            if lock.due.is_none(){return Some(Value::tuple([Value::Bool(false),Value::list([Value::Int(target)])]));}
        }else{
            let scan=self.sde()?.types.get(self.ball(id)?.type_id)?.attribute(ATTR_SCAN_RESOLUTION)?;
            let due=self.now_ms().checked_add(i64::try_from(lock_time_ms(scan,sig)).ok()?)?;
            self.starbases.control.leases.get_mut(&id)?.lock=Some(Lock{token,due:Some(due)});
        }
        Some(Value::tuple([Value::Bool(true),Value::list([])]))
    }
    pub(super) fn step_controllers(&mut self){
        self.check_controllers();
        let now=self.now_ms();
        self.starbases.control.ready.retain(|_,due|*due>now);
        let targets:Vec<_>=self.starbases.control.leases.iter().filter_map(|(&id,l)|Some((id,l.lock?))).collect();
        for (id,lock) in targets {
            if self.contact(id,lock.token).is_none(){self.drop_obo(id);continue;}
            if let Some(due)=lock.due {
                if now>=due {
                    if let Some(l)=self.starbases.control.leases.get_mut(&id){l.lock=Some(Lock{due:None,..lock});}
                    self.obo(id,"add",Some(lock.token.id()));
                }
            }else if !self.starbases.control.ready.contains_key(&id) && self.battery_running(id) && self.run_cycle(id,false).is_none(){
                self.end_cycle(id);
            }
        }
    }
}
