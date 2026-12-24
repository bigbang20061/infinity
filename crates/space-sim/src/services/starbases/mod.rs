//! `posMgr`, ship, dogma and inventory adapters for control towers.
//! Client: moonmining.py, playerOwned.py, invControllers.py. Physical stacks
//! are the only balances. The tower row precedes item locks in all writers;
//! jobs and cold starts use the same catch-up path as interactive mutations.
#[cfg(all(test, feature = "tests-services"))]
mod acceptance;
mod pos_mgr;
pub(crate) mod field;
pub(crate) mod facilities;
mod reinforcement;
mod loss;
pub(crate) mod control;
pub(crate) use reinforcement::{hit,TowerHit,ALERT_INTERVAL};
mod fuel;
mod jobs;
mod bays;
mod deployment;
#[cfg(all(test,feature="tests-services"))] mod tests;
pub(crate) use pos_mgr::{handles,dispatch,dogma};
pub(crate) use deployment::deploy;
pub(crate) use bays::{inventory,bind,scoop};
pub(crate) use jobs::{cold,registration};
pub use jobs::recover;

use std::sync::Arc;
use infinity_core::{consts::FLAG_CARGO,time::{now_ms,filetime_from_unix_ms}};
use infinity_storage::{Executor,dao::{self,starbases::{self as store,Tower}, items::{loading::{Item,ItemQuery},parent_locks::{LockRequest,LockStrength}}}};
use infinity_sde::{Sde,starbases::Tower as Spec};
use infinity_service::{call::{Call,CallError,CallResult,db_err,notify_error},corporation,identity::Identity,items::{load_items,item_row}};
use crate::{client::Client,db::outbox::{Outbox,dispatch_world},scheduler,space::{self,World}};
use marshal::Value;
use serde::{Serialize,Deserialize};
use pos_mgr::Settings;

// appConst.py: corpRoleStarbaseConfig and corpRoleStarbaseCaretaker.
const CONFIG:i64=1<<53;
const FUEL:i64=CONFIG | (1<<58);
const SECONDARY:i32=122;
fn invalid()->CallError {notify_error(infinity_core::messages::STRUCTURE_OPERATION_INVALID)}
fn require(ok:bool)->Result<(),CallError>{if ok {Ok(())} else {Err(invalid())}}

#[derive(Clone,Debug)]
pub(crate) struct Snapshot {
    pub item_id:i64,pub type_id:i32,pub corp_id:i64,pub system_id:i64,pub alliance_id:Option<i64>,
    pub position:[f64;3],pub pos_state:i64,pub pos_timestamp:Option<i64>,pub free:bool,
    pub version:i64,pub harmonic:i64,pub allow_corp:bool,pub allow_alliance:bool,
    pub field_id:Option<i64>,pub field_started_ms:Option<i64>,pub password_generation:i64,
    pub hp:[f64;3],pub pos_delay_ms:i64,pub alert_ms:Option<i64>,
}
fn snapshot(r:&Tower)->Result<Snapshot,CallError>{
    let settings=Settings::load(r)?;
    let pos_state=match r.phase.as_str(){"free"|"unanchoring"=>0,"anchoring"|"anchored"=>1,"onlining"=>2,"reinforced"=>3,"online"=>4,_=>return Err(invalid())};
    let (stamp,pos_delay_ms)=if pos_state==3 {
        let end=settings.reinforced_until.ok_or_else(invalid)?;
        (Some(end),end-r.started_ms.ok_or_else(invalid)?)
    }else{(r.started_ms,0)};
    Ok(Snapshot{item_id:r.item_id,type_id:r.type_id,corp_id:r.corp_id,system_id:r.system_id,alliance_id:r.alliance_id,
        position:r.position,pos_state,pos_timestamp:stamp.map(filetime_from_unix_ms),free:r.phase=="free",
        field_id:settings.field_id,field_started_ms:settings.field_started_ms,password_generation:settings.password_generation,
        hp:settings.hp,alert_ms:settings.alert_ms,pos_delay_ms,
        version:r.version,harmonic:if settings.field_id.is_some(){settings.harmonic}else{-1},
        allow_corp:settings.allow_corp,allow_alliance:settings.allow_alliance})
}
async fn publish(world:&World,s:Snapshot,removed:bool){
    scheduler::wake();
    if let Err(error)=world.project_starbase(s,removed).await {tracing::warn!(%error,"committed tower projection failed");}
}
async fn authorize(ex:&(impl Executor+?Sized),who:Identity,role:i64)->Result<(),CallError>{
    require(dao::corporations::registry::lock_admission(ex,&[],&[who.corp_id],&[who.char_id]).await?)?;
    require(corporation::has(ex,who.char_id,who.corp_id,role).await?)?;
    let current=dao::characters::ship::current(ex,who.char_id).await?.ok_or_else(invalid)?;
    require(current.station.is_none() && current.system==who.system_id && current.ship==who.ship_id && current.corporation==who.corp_id)
}
async fn audience(ex:&(impl Executor+?Sized),corp:i64)->Result<Vec<i64>,CallError>{
    let members=dao::alliances::pilots(ex,None,Some(corp)).await?;
    let authorities=dao::characters::roles::authorities(ex,&members).await?;
    Ok(authorities.into_iter().filter(|a|corporation::allows(a,corp,FUEL)).map(|a|a.character).collect())
}
async fn one(ex:&(impl Executor+?Sized),sde:&Sde,id:i64)->Result<Item,CallError>{
    load_items(ex,sde,ItemQuery::Id(id)).await?.into_iter().next().ok_or_else(invalid)
}
struct Change(Snapshot,Vec<store::facilities::Facility>);
impl Change {
    async fn project(self,world:&World,removed:bool){
        for child in self.1 {facilities::publish(world,child).await;}
        publish(world,self.0,removed).await;
    }
}
async fn save(ex:&(impl Executor+?Sized),r:&mut Tower,settings:&mut Settings)->Result<Change,CallError>{
    settings.sync_field(ex,r).await?;
    let children=if r.phase=="anchored" {facilities::cascade(ex,r.item_id,false).await?}else{vec![]};
    r.settings=serde_json::to_string(settings).map_err(db_err)?;
    r.version=store::save(ex,r).await?.ok_or_else(invalid)?;
    jobs::schedule(ex,r).await?;
    Ok(Change(snapshot(r)?,children))
}
fn transition(r:&mut Tower,phase:&str,start:Option<i64>,due:Option<i64>){
    r.phase=phase.into();r.started_ms=start;r.due_ms=due;r.generation+=1;
}

/// An actor sample is never acquired with SQL locks held. Refuse an operation
/// prepared for a tower that has since moved, changed hands or been relaunched.
#[derive(Clone,Copy)]
struct Access {who:Identity, ship:i64,system:i64,id:i64,version:i64,position:[f64;3]}
impl Access {
    async fn sample(c:&Client,r:&Tower,transfer:bool)->Result<Self,CallError>{
        let who=Identity::from_session(&c.session);
        let ship=who.ship_id.ok_or_else(invalid)?;
        let system=c.session.int("solarsystemid").ok_or_else(invalid)?;
        require(who.station_id.is_none() && who.system_id==Some(system) && r.system_id==system && who.corp_id==r.corp_id)?;
        let spec=c.sde.starbases.deployable(r.type_id).ok_or_else(invalid)?;
        let (pilot,radius,position)=c.world.starbase_position(system,ship,who.char_id,Some(r.item_id),None).await.map_err(|_|invalid())?;
        let position=position.ok_or_else(invalid)?;
        let center=space::dist(pilot,position);
        let surface=center-spec.radius-radius;
        require(center.is_finite() && surface.is_finite() && (center<spec.shield_radius || if transfer {surface<=2500.0} else {surface<5000.0}) && (r.phase!="free" || surface<=30000.0))?;
        Ok(Self{who,ship,system,id:r.item_id,version:r.version,position})
    }
    async fn lock(self,ex:&(impl Executor+?Sized),role:i64)->Result<Tower,CallError>{
        authorize(ex,self.who,role).await?;
        let r=store::get(ex,self.id,true).await?.ok_or_else(invalid)?;
        require(r.version==self.version && r.corp_id==self.who.corp_id && r.system_id==self.system)?;
        Ok(r)
    }
}
