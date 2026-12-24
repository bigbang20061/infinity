//! Customs inventory and orbital authority for menusvc.py, importExportUI.py and
//! orbitalConfiguration.py. Office and skyhook rows serialize personal cargo;
//! reagent storage and its extraction ACL are independent of this inventory.
use crate::{client::Client,db::outbox::{Outbox,dispatch_world},scheduler,space::{self,World}};
use infinity_core::{consts::{ROLE_STATION_MANAGER,FLAG_CARGO,FILETIME_SECOND},time::filetime_now};
use infinity_sde::Sde;
use infinity_service::{call::{Call,CallResult,CallError,db_err,notify_error},identity::Identity,corporation,items::load_items};
use infinity_storage::{Executor,dao::{self,customs::{self as store,Office,Settings,GANTRY,POCO,INTERBUS,INTERBUS_OWNER,FREE,ANCHORED,ANCHORING,UNANCHORING,UPGRADING,REINFORCED},items::loading::{Item,ItemQuery}}};
use marshal::Value;

pub(crate) mod bays;
pub(crate) mod exchange;
mod deployment;
mod orbits;
mod jobs;
mod pos_mgr;
mod planet_orbital_registry_broker;
pub(crate) mod loss;
mod orbital;
#[cfg(all(test,feature="tests-services"))]
mod tests;

pub(crate) use deployment::{deploy,scoop};
pub(crate) use jobs::{registration,cold,enter_reinforced};
pub use jobs::recover;
pub(crate) use loss::destroy;
pub(crate) use pos_mgr::orbital;
pub(crate) use planet_orbital_registry_broker::registry;

// SDE typeMaterials[2233], typeDogma[3962] and corpRoleStarbaseConfig.
const MATERIALS:[i32;4]=[2867,2871,2872,2876];
const REQUIRED:i32=8;
const STARBASE_CONFIG:i64=1<<53;
const ANCHORING_SKILL:i32=11584;
fn invalid()->CallError {notify_error(infinity_core::messages::STRUCTURE_OPERATION_INVALID)}
fn require(ok:bool)->Result<(),CallError>{if ok {Ok(())} else {Err(invalid())}}
async fn manage(ex:&impl Executor,actor:i64,corp:i64)->Result<(),CallError>{
    require(corporation::has(ex,actor,corp,ROLE_STATION_MANAGER|STARBASE_CONFIG).await?)
}
async fn pilot(ex:&impl Executor,who:Identity)->Result<(),CallError>{
    require(dao::corporations::registry::lock_admission(ex,&[],&[who.corp_id],&[who.char_id]).await?)?;
    let current=dao::characters::ship::current(ex,who.char_id).await?.ok_or_else(invalid)?;
    require(current.station.is_none() && current.system==who.system_id && current.ship==who.ship_id && current.corporation==who.corp_id)
}
async fn authorize(ex:&impl Executor,sde:&Sde,who:Identity)->Result<(),CallError>{
    pilot(ex,who).await?;
    manage(ex,who.char_id,who.corp_id).await?;
    require(infinity_service::skills::snapshot_at(ex,sde,who.char_id,filetime_now()).await?.level(ANCHORING_SKILL)>=1)
}
async fn one(tx:&impl Executor,sde:&Sde,id:i64)->Result<Item,CallError>{
    load_items(tx,sde,ItemQuery::Id(id)).await?.into_iter().next().ok_or_else(invalid)
}
async fn bound(c:&Client,call:&Call<'_>)->Result<Option<(Identity,Office)>,CallError>{
    let Some(Value::Int(id))=call.args.first() else{return Ok(None)};
    let Some(o)=store::get(&c.db,*id).await? else{return Ok(None)};
    let who=Identity::from_session(&c.session);
    require(call.bound && matches!(call.bind_params,Some(Value::Int(v)) if *v==o.system_id)
        && who.char_id>0 && who.ship_id.is_some() && c.session.int("solarsystemid")==Some(o.system_id)
        && who.station_id.is_none() && (matches!(call.kwargs,Value::None)||matches!(call.kwargs,Value::Dict(v) if v.is_empty())))?;
    Ok(Some((who,o)))
}
