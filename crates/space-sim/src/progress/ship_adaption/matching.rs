//! Approved server-side adaptation predicate mappings, not retail enum authority.
//! The immutable catalogue validates all twenty retained families at activation;
//! these predicates implement the eighteen published families without text parsing.
//! Mission source-hull predicates are independent of passive-effect target hulls.

use infinity_storage::dao::ship_adaption::missions::UniqueTarget;
use crate::lua::content::adaption::{raw::Mission, tasks::{self, SOURCE_HULL, ECM_SOURCE_HULL, DESTINATION_SECURITY, DESTINATION_UNIQUE as DESTINATION_KEY, AGENT_LEVEL as MISSION_LEVEL}};
use super::source::Fact;

/// Approved content-policy family identifiers. The two unpublished families are
/// intentionally absent from runtime facts; the catalogue still validates them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub(super) enum Family {
    Npc = tasks::NPC_KILL,
    Travel = tasks::ARRIVAL,
    Relic = tasks::RELIC_SITE,
    Data = tasks::DATA_SITE,
    Player = tasks::PLAYER_KILL,
    Shield = tasks::REMOTE_SHIELD,
    Armor = tasks::REMOTE_ARMOR,
    Capacitor = tasks::CAP_TRANSFER,
    Jam = tasks::ECM,
    Damp = tasks::SENSOR_DAMP,
    Web = tasks::WEB,
    Paint = tasks::TARGET_PAINT,
    Disrupt = tasks::WARP_DISRUPT,
    Scramble = tasks::WARP_SCRAMBLE,
    WeaponDisrupt = tasks::WEAPON_DISRUPT,
    Leech = tasks::NOSFERATU,
    Neutralize = tasks::NEUTRALIZER,
    Mission = tasks::AGENT_MISSION,
}

/// Both retained spellings mean victim-character occurrence uniqueness.
const VICTIM_KEYS: [i64; 2] = [tasks::VICTIM_UNIQUE, tasks::VICTIM_UNIQUE_ALTERNATE];
/// Approved EWAR target-character occurrence keys, one per targeted family.
const EWAR_KEYS: [i64; 7] = [tasks::ECM_TARGET, tasks::SENSOR_DAMP_TARGET, tasks::WEB_TARGET, tasks::TARGET_PAINT_TARGET, tasks::WARP_DISRUPT_TARGET, tasks::WARP_SCRAMBLE_TARGET, tasks::WEAPON_DISRUPT_TARGET];

pub(super) fn matches(mission: &Mission, fact: &Fact) -> bool {
    if mission.event_type != fact.family as i64 { return false; }
    mission.and_eq_conditions.iter().flatten().all(|condition| match condition.condition_type {
        SOURCE_HULL | ECM_SOURCE_HULL => i64::from(fact.hull) == condition.value,
        MISSION_LEVEL => fact.mission_level == Some(condition.value),
        DESTINATION_KEY => fact.destination.is_some(),
        code if VICTIM_KEYS.contains(&code) || EWAR_KEYS.contains(&code) => fact.target_player.is_some(),
        _ => false,
    }) && mission.and_is_exist_conditions.iter().flatten().all(|condition| {
        condition.condition_type == DESTINATION_SECURITY
            && fact.security_class.is_some_and(|class| condition.values.contains(&class))
    })
}

pub(super) fn unique(mission: &Mission, fact: &Fact) -> Option<UniqueTarget> {
    // A source hull's historical unique flag never imposes a hull cooldown.
    // Only the approved target key predicates create task-scoped U24 history.
    for condition in mission.and_eq_conditions.iter().flatten() {
        if condition.condition_type == DESTINATION_KEY { return fact.destination.map(UniqueTarget::System); }
        if VICTIM_KEYS.contains(&condition.condition_type) || EWAR_KEYS.contains(&condition.condition_type) {
            return fact.target_player.map(UniqueTarget::Character);
        }
    }
    None
}

#[cfg(all(test, feature = "tests-content"))]
mod tests;
