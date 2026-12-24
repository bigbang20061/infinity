//! Routing for persistent map history, industry starts and personal visits consumed by
//! `eve/client/script/ui/shared/mapView/mapViewColorHandler.py`,
//! `eve/client/script/ui/shared/mapView/filters/mapFilterVisited.py` and
//! `eve/client/script/ui/shared/mapView/filters/mapFilterJobs24Hours.py`.
//! DAOs read map telemetry and industry jobs; visits persist independently of
//! history retention. World/actor crash gaps can lose telemetry observations.
//! Live presence and permitted beacon overlays read World/fleet state, and agent
//! standings use shared raw standing rows (the client applies skill bonuses). Topology and faction
//! warfare history are not supported by this telemetry.
mod map;
mod live;
#[cfg(all(test, feature = "tests-content"))] mod live_tests;
pub(crate) mod events;
pub(crate) mod retention;
#[cfg(all(test, feature = "tests-content"))] mod tests;
#[cfg(all(test, feature = "tests-content"))] mod industry_tests;

use crate::client::Client;
use infinity_service::call::{Call, CallResult};

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    map::dispatch(c, call).await
}
