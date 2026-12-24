//! SDE virtual module cycles. The facility is the spatial source, while
//! the online pilot owns the native combat fact and safety decision. Like
//! other actor effects the first accepted payload starts the cooldown.
use super::*;
use crate::services::crimewatch::law;
use infinity_core::time::{filetime_now,ms_to_seconds};

impl System {
    pub(crate) fn battery_running(&self,id:i64)->bool {
        self.starbases.control.leases.get(&id).is_some_and(|l|l.cycle.is_some())
    }

    pub(crate) fn battery_debits(&self,id:Option<i64>)->Debits {
        self.starbases.control.dirty.iter().filter(|(_,row)|id.is_none_or(|id|id==row.location_id))
            .map(|(&key,&row)|(key,row)).collect()
    }

    pub(crate) fn ack_battery_debits(&mut self,saved:&Debits){
        for (id,row) in saved {
            let dirty=&mut self.starbases.control.dirty;
            if let Some(current)=dirty.get_mut(id) {
                if current.expected_quantity!=row.expected_quantity {continue;}
                if current.quantity==row.quantity {dirty.remove(id);}
                else if let Some(after)=row.quantity {current.expected_quantity=after;}
            }
        }
    }

    pub(crate) fn battery_start(&mut self,p:Operator,id:i64,requested:i32,target:i64,repeats:i64,item:Item)->Option<Value> {
        let now=self.now_ms();
        let lease=self.starbases.control.leases.get(&id)?;
        let lock=lease.lock?;
        if !self.controls_battery(p,id) || lease.cycle.is_some() || lock.due.is_some() || lock.token.id()!=target
            || self.starbases.control.ready.get(&id).is_some_and(|&at|at>now) {return None;}
        let ty=self.ball(id)?.type_id;
        let sde=self.sde()?;
        if effect(sde,ty)!=Some(requested) {return None;}
        let speed=sde.types.get(ty)?.attribute(if requested==LAUNCH {LAUNCH_DURATION}else{ATTR_RATE_OF_FIRE})?;
        if !speed.is_finite() || speed<1. {return None;}
        let duration=speed.ceil() as i64;
        self.starbases.control.leases.get_mut(&id)?.cycle=Some(Cycle{item,effect:requested,duration,repeats});
        if self.run_cycle(id,true).is_none(){
            self.starbases.control.leases.get_mut(&id)?.cycle=None;
            return None;
        }
        Some(Value::Int(1))
    }

    pub(crate) fn battery_stop(&mut self,p:Operator,id:i64,requested:i32)->Option<Value>{
        if !self.controls_battery(p,id) || effect(self.sde()?,self.ball(id)?.type_id)!=Some(requested){return None;}
        self.end_cycle(id);
        Some(Value::None)
    }

    fn cycle_event(&mut self,id:i64,start:bool){
        let lease=&self.starbases.control.leases[&id];
        let (Some(cycle),Some(lock))=(&lease.cycle,lease.lock) else{return};
        let effect=Value::Int(cycle.effect.into());
        let now=Value::Int(filetime_now());
        let env=Value::tuple([Value::Int(id),Value::Int(lease.pilot.character),Value::Int(id),Value::Int(lock.token.id()),
            combat::targeting_charges::charge_key(id,cycle.item.flag_id,cycle.item.type_id),Value::list([]),effect.clone()]);
        let args=vec![Value::Int(id),effect,now.clone(),Value::Bool(start),Value::Bool(start),env,now,
            Value::Float(cycle.duration as f64),Value::Int(cycle.repeats),Value::None];
        self.emit_scene_notify(lease.observer,"OnGodmaShipEffect",args);
    }

    pub(super) fn end_cycle(&mut self,id:i64){
        if self.battery_running(id){
            self.cycle_event(id,false);
            if let Some(l)=self.starbases.control.leases.get_mut(&id){l.cycle=None;}
        }
    }

    pub(super) fn run_cycle(&mut self,id:i64,first:bool)->Option<()> {
        let l=self.starbases.control.leases.get(&id)?;
        let p=l.pilot;
        let token=l.lock?.token;
        let c=l.cycle.as_ref()?;
        if (!first && c.repeats==0) || c.item.quantity<=0 || !self.valid_lease(id,l){return None;}
        let (distance,_)=self.contact(id,token)?;
        let target=token.id();
        if self.starbases.live.get(&target).is_some_and(|t|t.pos_state==3) || self.is_damage_immune(target){return None;}
        let ty=self.ball(id)?.type_id;
        let sde=self.sde()?;
        let facility=sde.types.get(ty)?;
        let ammo=sde.types.get(c.item.type_id)?;
        let (reach,multiplier)=if c.effect==LAUNCH {
            (ammo.attribute(ATTR_MAX_VELOCITY)?*ms_to_seconds(ammo.attribute(ATTR_EXPLOSION_DELAY)?),
                facility.attribute(ATTR_MISSILE_DAMAGE_MULTIPLIER).unwrap_or(1.))
        }else{
            (facility.attribute(ATTR_MAX_RANGE)?+facility.attribute(ATTR_FALLOFF).unwrap_or_default(),facility.attribute(ATTR_DAMAGE_MULTIPLIER)?)
        };
        if !reach.is_finite() || distance>reach || reach<=0. {return None;}
        let raw=crate::services::starbases::control::payload(ammo.type_id,sde,multiplier)?;
        if !raw.iter().any(|v|*v>0.) || raw.iter().any(|v|!v.is_finite() || *v<0.) {return None;}
        let due=self.now_ms().checked_add(c.duration)?;
        let source=combat::damage::DamageSource{attacker_id:Some(p.character),attacker_ball_id:Some(id),
            source_ship_id:Some(id),source_ship_type:Some(ty),weapon_type_id:Some(ty),..Default::default()};
        let effect=c.effect;
        if self.starbase_target(target){
            if !self.starbase_damage(target,raw,false,&source,false){return None;}
        }else{
            self.proxy_hit(p,id,effect,target,raw,source)?;
        }
        self.starbases.control.ready.insert(id,due);
        if first {self.cycle_event(id,true);}
        let lease=self.starbases.control.leases.get_mut(&id)?;
        let cycle=lease.cycle.as_mut()?;
        if !first {cycle.repeats-=1;}
        let item=&mut cycle.item;
        let new=item.quantity-1;
        let dirty=self.starbases.control.dirty.entry(item.item_id).or_insert_with(||QuantityChange::new(item,None));
        dirty.quantity=(new>0).then_some(new);
        let change=combat::quantity_change(p.character,id,item.flag_id,item.type_id,new,item.quantity);
        item.quantity=new;
        let observer=lease.observer;
        self.emit_scene_notify(observer,"OnModuleAttributeChanges",vec![change]);
        Some(())
    }

    fn proxy_hit(&mut self,p:Operator,id:i64,effect:i32,target:i64,raw:[f64;4],mut source:combat::damage::DamageSource)->Option<()> {
        let world=self.world.upgrade()?;
        let system=self.system_id();
        let generation=crate::space::targeting::next_generation();
        let origin=self.combat_fact_origin(p.ship);
        let result=(||{
            let facts=self.prepare_combat_source(p.ship,Some(id),Some(effect.into()),source.weapon_type_id,origin,
                generation,1,1, |_|true).ok()?;
            source.facts=Some(facts);
            let admission=self.combat_entity(target).and_then(|victim|self.accept_offense(&facts,target,victim.incarnation,false).ok());
            let Some(offense)=admission else{self.finish_combat_attempt(&facts);return None};
            let mut receipt=None;
            if let Some(offense)=offense {
                let attempt=law::CrimeAttempt::new(offense.event.clone(),offense.key,facts);
                let (tx,rx)=tokio::sync::oneshot::channel();
                let owner=world.clone();
                if !self.try_defer(async move {
                    if rx.await==Ok(true){law::run_attempt(Some(owner),system,facts,offense.event).await;}
                }) || !self.attach_crime_attempt(&facts,attempt.clone()){
                    self.finish_combat_attempt(&facts);return None;
                }
                attempt.hold_acceptance(tx);
                receipt=Some(attempt);
                source.illegal=true;
            }
            let outcome=combat::damage::apply_damage_in_actor(self,world.db(),system,target,raw,source,false);
            if let Some(attempt)=receipt {
                if matches!(&outcome,Ok(Some(_))){attempt.accept_owned();}
                else{attempt.cancel_owned();attempt.finish(law::CrimeDisposition::Aborted);}
            }
            let (_,loss)=outcome.ok()??;
            if let Some(loss)=loss {
                self.defer(async move {if !matches!(loss.await,Ok(Ok(()))){tracing::warn!(target_id=target,"POS loss settlement failed");}});
            }
            Some(())
        })();
        let _=self.retire_combat_source(generation);
        result
    }
}
