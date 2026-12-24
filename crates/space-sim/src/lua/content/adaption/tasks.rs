//! Mission predicate admission for the approved adaptation content policy.
//! Numeric event meanings are server policy, not a recovered client enum.
//! Shapes come from the retained node records consumed by adaptTreeSvc.py;
//! this validator admits all twenty retained families without publishing the
//! two families absent from configured trees. Matching and U24 storage remain
//! with the progress consumer; unknown predicate shapes never mean true.

use anyhow::{ensure, Result};
use super::raw::Mission;

// Approved server content-policy event families.
pub(crate) const NPC_KILL: i64 = 10100;
pub(crate) const ARRIVAL: i64 = 10200;
pub(crate) const RELIC_SITE: i64 = 10800;
pub(crate) const DATA_SITE: i64 = 11000;
pub(crate) const COMBAT_SITE: i64 = 11100;
pub(crate) const PLAYER_KILL: i64 = 11500;
pub(crate) const REMOTE_SHIELD: i64 = 11700;
pub(crate) const REMOTE_ARMOR: i64 = 11800;
pub(crate) const MINING_BURST: i64 = 12400;
pub(crate) const CAP_TRANSFER: i64 = 12500;
pub(crate) const ECM: i64 = 12800;
pub(crate) const SENSOR_DAMP: i64 = 12900;
pub(crate) const WEB: i64 = 13000;
pub(crate) const TARGET_PAINT: i64 = 13100;
pub(crate) const WARP_DISRUPT: i64 = 13200;
pub(crate) const WARP_SCRAMBLE: i64 = 13300;
pub(crate) const WEAPON_DISRUPT: i64 = 13400;
pub(crate) const NOSFERATU: i64 = 13500;
pub(crate) const NEUTRALIZER: i64 = 13600;
pub(crate) const AGENT_MISSION: i64 = 13900;

// Retained predicate selectors bound by the approved server content policy.
pub(crate) const SOURCE_HULL: i64 = 9901;
pub(crate) const DESTINATION_SECURITY: i64 = 9903;
pub(crate) const DESTINATION_UNIQUE: i64 = 10202;
pub(crate) const VICTIM_UNIQUE: i64 = 11502;
pub(crate) const VICTIM_UNIQUE_ALTERNATE: i64 = 11503;
pub(crate) const ECM_SOURCE_HULL: i64 = 12801;
pub(crate) const ECM_TARGET: i64 = 12802;
pub(crate) const SENSOR_DAMP_TARGET: i64 = 12902;
pub(crate) const WEB_TARGET: i64 = 13002;
pub(crate) const TARGET_PAINT_TARGET: i64 = 13102;
pub(crate) const WARP_DISRUPT_TARGET: i64 = 13202;
pub(crate) const WARP_SCRAMBLE_TARGET: i64 = 13302;
pub(crate) const WEAPON_DISRUPT_TARGET: i64 = 13402;
pub(crate) const AGENT_LEVEL: i64 = 13902;

/// Admit exactly the known conjunction shapes, including required selectors.
/// Source-hull uniqueness flags in the two kill families are preserved but do
/// not introduce a hull cooldown under the approved policy.
pub(crate) fn validate_mission(task: &Mission) -> Result<()> {
    ensure!(task.max_progress > 0 && task.max_progress <= i64::from(u32::MAX), "invalid mission progress limit");
    ensure!(task.or_eq_conditions.as_ref().is_none_or(Vec::is_empty)
        && task.or_is_exist_conditions.as_ref().is_none_or(Vec::is_empty)
        && task.and_range_conditions.as_ref().is_none_or(Vec::is_empty)
        && task.or_range_conditions.as_ref().is_none_or(Vec::is_empty), "unsupported nonempty mission OR/range predicates");
    let target = match task.event_type {
        NPC_KILL | RELIC_SITE | DATA_SITE | COMBAT_SITE | REMOTE_SHIELD | REMOTE_ARMOR
        | MINING_BURST | CAP_TRANSFER | NOSFERATU | NEUTRALIZER | AGENT_MISSION => None,
        ARRIVAL => Some(DESTINATION_UNIQUE),
        PLAYER_KILL => Some(VICTIM_UNIQUE),
        ECM => Some(ECM_TARGET), SENSOR_DAMP => Some(SENSOR_DAMP_TARGET), WEB => Some(WEB_TARGET),
        TARGET_PAINT => Some(TARGET_PAINT_TARGET), WARP_DISRUPT => Some(WARP_DISRUPT_TARGET),
        WARP_SCRAMBLE => Some(WARP_SCRAMBLE_TARGET), WEAPON_DISRUPT => Some(WEAPON_DISRUPT_TARGET),
        _ => anyhow::bail!("unsupported mission event family {}", task.event_type),
    };
    let (mut source_seen, mut target_seen, mut level_seen) = (false, false, false);
    for condition in task.and_eq_conditions.iter().flatten() {
        match condition.condition_type {
            SOURCE_HULL | ECM_SOURCE_HULL => {
                ensure!(!source_seen && condition.value > 0 && i32::try_from(condition.value).is_ok(), "invalid or duplicate source hull predicate");
                ensure!(condition.condition_type == SOURCE_HULL || task.event_type == ECM, "unexpected source hull selector");
                ensure!(condition.should_unique_in_period == 0
                    || (condition.should_unique_in_period == 1 && condition.condition_type == SOURCE_HULL
                        && matches!(task.event_type, NPC_KILL | PLAYER_KILL)), "unsupported source hull uniqueness flag");
                source_seen = true;
            }
            AGENT_LEVEL => {
                ensure!(task.event_type == AGENT_MISSION && !level_seen
                    && condition.value > 0 && condition.should_unique_in_period == 0, "unsupported agent level predicate");
                level_seen = true;
            }
            code => {
                let alternate_victim = task.event_type == PLAYER_KILL && code == VICTIM_UNIQUE_ALTERNATE;
                ensure!(!target_seen && (target == Some(code) || alternate_victim)
                    && condition.value == 0 && condition.should_unique_in_period == 1, "unsupported mission target predicate");
                target_seen = true;
            }
        }
    }
    ensure!(source_seen && target_seen == target.is_some(), "missing required mission selector");
    let security = task.and_is_exist_conditions.as_deref().unwrap_or_default();
    if task.event_type == ARRIVAL {
        ensure!(security.len() == 1 && security[0].condition_type == DESTINATION_SECURITY
            && security[0].values == [0, 1], "unsupported destination security predicate");
    } else {
        ensure!(security.is_empty(), "unexpected mission existence predicate");
    }
    Ok(())
}
