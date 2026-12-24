//! ESS scenes, bank links, encrypted-bond thefts and persistent bounty ledgers.
//! Mirrors dynamicResourceSvc and dynamicresources/client/ess using resident
//! SDE/content, game.ess_* and the shared job scheduler. Online links are
//! actor-local; reserve windows and their empty offline pulses survive restart.

pub(crate) mod autopay;
pub(crate) mod dbs;
mod bonds;
pub(crate) mod content;
pub(crate) mod gate;
pub(crate) mod scene;
mod authority;
mod bank_links;
pub(crate) mod notifications;
pub(crate) mod main_bank;
pub(crate) mod reserve;
mod reserve_jobs;
mod dynamic_bounty_mgr;
mod dynamic_resource_cache_mgr;
mod ess_mgr;
pub mod initialize;
pub(crate) mod settlement;
pub(crate) mod timers;
pub(crate) mod wire;

use crate::client::Client;
use infinity_service::call::{Call, CallResult};

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "dynamicBountyMgr" => dynamic_bounty_mgr::dispatch(c, call).await,
        "dynamicResourceCacheMgr" => dynamic_resource_cache_mgr::dispatch(c, call).await,
        "essMgr" => ess_mgr::dispatch(c, call).await,
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;
