//! Two-stage random-jump filament deployment and owner-triggered cohort travel.
//! Mirrors randomJumpSvc.py, randomJumpController.py and filamentSpoolup.py.
//! Resident SDE dogma and authored pools select destinations; game items, fleet
//! seats, character settings and Crimewatch authorize the frozen cohort. Trace
//! balls and spool/decay timers are process-local: expiry or restart never refunds
//! the deployment. Ordinary boarding owns the only atomic group transfer engine.
use std::sync::Arc;
use infinity_core::session::OnlineSession;
use infinity_service::call::{Call, CallError, CallResult};
use marshal::Value;
use crate::{client::Client, space::World};

mod activation;
mod admission;
mod attributes;
mod error;
mod item;
mod destination;
mod trace;
mod transfer;

use attributes::Attributes;
use error::{Code, Argument};

/// SDE inventory groups `RandomJumpKeys` and `TriglavianJumpKeys`.
const KEY_GROUPS: [i32; 2] = [infinity_core::consts::GROUP_RANDOM_JUMP_KEYS, infinity_core::consts::GROUP_TRIGLAVIAN_JUMP_KEYS];
/// SDE `typeNeedlejackTrace` and `typeTriglavianSpaceTrace`, in key-group order.
const TRACE_TYPES: [i32; 2] = [53451, 56693];

#[derive(Clone)]
struct Member {
    expected: OnlineSession,
    incarnation: u64,
}

fn failure(code: Code, args: impl IntoIterator<Item = i64>) -> CallError {
    error::refusal(vec![error::entry(code, args.into_iter().map(Argument::Integer))])
}
fn unavailable() -> CallError { failure(Code::NotActive, []) }

/// The existing boarding cohort engine calls this only for an admitted trace.
/// It never consumes the deployment item a second time.
pub(crate) struct Cost {
    reservation: Arc<trace::Reservation>,
    capacities: Vec<crate::services::inventory::hold_storage::HoldCapacity>,
}

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match (call.service, call.method) {
        ("randomJumpMgr", "ActivateRandomJumpFilament") => Some(activation::activate(c, call).await),
        _ => None,
    }
}

pub(crate) async fn component(c: &mut Client, call: &Call<'_>) -> CallResult {
    if call.args.len() != 3
        || call.args.get(1).and_then(Value::as_text).as_deref() != Some("filamentSpoolup")
        || call.args.get(2).and_then(Value::as_text).as_deref() != Some("JumpThroughRandomFilamentGate") {
        return Err(unavailable());
    }
    let id = call.args.first().and_then(Value::as_int).ok_or_else(unavailable)?;
    transfer::jump(c, id).await
}

#[cfg(all(test, feature = "tests-ships", feature = "tests-runtime"))]
mod tests;
