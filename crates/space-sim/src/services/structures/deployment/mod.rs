//! Upwell custody and timers for ui/services/structure/structureDeployment.py.
//! game.structures references a single game.items root; no services or core installation.
use crate::{client::Client, db::outbox::{Outbox, dispatch_world}, scheduler, space::World};
use infinity_core::{consts::{FILETIME_SECOND, FILETIME_DAY, ROLE_DIRECTOR, ROLE_STATION_MANAGER}, time::filetime_now};
use infinity_service::{call::{Call, CallError, CallResult, db_err, notify_error}, corporation, identity::Identity, structure_profiles::lock_binding};
use infinity_storage::{Executor, dao::{self, structures::state::{self as store, Structure}}};
use marshal::Value;

mod cargo;
mod management;
mod notices;
pub mod jobs;
mod rpc;
#[cfg(all(test, feature="tests-services"))]
mod tests;

pub(crate) use cargo::scoop;
pub(crate) use rpc::{handle, set_description, transfer};

fn invalid() -> CallError { notify_error(infinity_core::messages::STRUCTURE_OPERATION_INVALID) }
fn require(ok:bool) -> Result<(), CallError> { if ok {Ok(())} else {Err(invalid())} }

async fn authorize(tx:&impl Executor, who:Identity, recipient:Option<i64>, role:i64, in_space:bool)->Result<(),CallError>{
    let mut corps = [who.corp_id, recipient.unwrap_or(who.corp_id)];
    corps.sort_unstable();
    let owners = if recipient.is_some() { &corps[..] } else { &corps[..1] };
    require(dao::corporations::registry::lock_admission(tx,&[],owners,&[who.char_id]).await?)?;
    require(corporation::has(tx,who.char_id,who.corp_id,role).await?)?;
    if in_space {
        let current=dao::characters::ship::current(tx,who.char_id).await?.ok_or_else(invalid)?;
        require(current.station.is_none() && current.system==who.system_id && current.ship==who.ship_id && current.corporation==who.corp_id)?;
    }
    Ok(())
}
