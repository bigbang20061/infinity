//! Pure militia combat hostility from `facwarCommon.IsCombatEnemyFaction`.
//! Only actual enrollment IDs participate; racial affiliation, neutral owners
//! and unknown factions do not imply hostility. No persistent state is read.
use super::{FACTION_AMARR, FACTION_ANGEL_CARTEL, FACTION_CALDARI, FACTION_GALLENTE, FACTION_GURISTAS, FACTION_MINMATAR};

/// The client's symmetric six-faction combat-enemy matrix.
pub fn is_combat_enemy(a: Option<i64>, b: Option<i64>) -> bool {
    matches!((a, b),
        (Some(FACTION_CALDARI), Some(FACTION_GALLENTE | FACTION_GURISTAS))
        | (Some(FACTION_GALLENTE), Some(FACTION_CALDARI | FACTION_GURISTAS))
        | (Some(FACTION_GURISTAS), Some(FACTION_CALDARI | FACTION_GALLENTE))
        | (Some(FACTION_AMARR), Some(FACTION_MINMATAR | FACTION_ANGEL_CARTEL))
        | (Some(FACTION_MINMATAR), Some(FACTION_AMARR | FACTION_ANGEL_CARTEL))
        | (Some(FACTION_ANGEL_CARTEL), Some(FACTION_AMARR | FACTION_MINMATAR)))
}
