//! Structure ACL decisions are independent of physical service availability.
//! Writers use the same default selection for deployment and ownership transfer.
mod evaluation;
pub mod spec;
#[cfg(test)]
mod tests;

use crate::call::{CallError, notify_error};
use infinity_core::messages::structures as msg;
use infinity_storage::{Executor, dao::structures::profiles};

pub use crate::access_groups::{AccessSubject, load_subject};
pub use evaluation::{AccessRequest, evaluate, evaluate_batch, dockable_profile_ids, visible_profile_ids};
pub use spec::{Decision, SettingValue};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StructureBinding {
    pub profile_id: i64,
    pub reinforce_weekday: i64,
    pub reinforce_hour: i64,
}

/// Requires a transaction. Do not create or silently select a default for an
/// explicit profile. A missing default only seeds docking for the live roster.
pub async fn lock_binding(tx: &(impl Executor + ?Sized), owner_corp_id: i64,
    requested_profile_id: Option<i64>, require_accept_structures: bool) -> Result<StructureBinding, CallError> {
    if !profiles::lock_corporation(tx, owner_corp_id).await? {
        return Err(notify_error(msg::INVALID_BINDING));
    }
    let defaults = profiles::defaults::lock(tx, owner_corp_id).await?;
    if require_accept_structures && !defaults.accept_structures {
        return Err(notify_error(msg::TRANSFER_REFUSED));
    }
    let profile_id = match requested_profile_id {
        Some(id) => profiles::lock(tx, owner_corp_id, id).await?
            .ok_or_else(|| notify_error(msg::INVALID_BINDING))?.profile_id,
        None => match profiles::lock_default(tx, owner_corp_id).await? {
            Some(profile) => profile.profile_id,
            None => profiles::seed_default(tx, owner_corp_id, msg::DEFAULT_PROFILE_NAME, spec::DOCK).await?,
        },
    };
    Ok(StructureBinding { profile_id, reinforce_weekday: 255, reinforce_hour: defaults.reinforce_hour })
}
