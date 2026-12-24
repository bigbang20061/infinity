//! Natural faction-warfare completion and highest-damage kill facts.
//! Mirrors facwarCommon combat hostility and retains transaction-time snapshots
//! from complex settlement and ship loss, not live entities or client objects.
//! Source identities share the existing progress journal; partial completions,
//! administrative rewards and final-blow-derived credits are not represented.

use super::GameEvent;
use infinity_service::facts::{FactContext, FactOrigin};

pub(crate) fn metadata(event: &GameEvent) -> Option<(i64, &FactContext)> {
    match event {
        GameEvent::FactionWarfareComplexCaptured { occurred_at, context, .. }
        | GameEvent::FactionWarfareComplexDefended { occurred_at, context, .. }
        | GameEvent::FactionWarfareMostDamageKill { occurred_at, context, .. } => Some((*occurred_at, context)),
        _ => None,
    }
}

pub(crate) fn subject(event: &GameEvent) -> Option<i64> {
    match event {
        GameEvent::FactionWarfareComplexCaptured { char_id, .. }
        | GameEvent::FactionWarfareComplexDefended { char_id, .. }
        | GameEvent::FactionWarfareMostDamageKill { char_id, .. } => Some(*char_id),
        _ => None,
    }
}

/// Full business source key, identical for journaling and receipt validation.
pub(crate) fn source_key(event: &GameEvent) -> Option<String> {
    let (id, char_id) = match event {
        GameEvent::FactionWarfareComplexCaptured { site_id, char_id, .. }
        | GameEvent::FactionWarfareComplexDefended { site_id, char_id, .. } => (*site_id, *char_id),
        GameEvent::FactionWarfareMostDamageKill { loss_id, char_id, .. } => (*loss_id, *char_id),
        _ => return None,
    };
    Some(format!("{}:{id}:{char_id}", event.kind()))
}

pub(crate) fn validate(event: &GameEvent) -> anyhow::Result<()> {
    let (time, context) = metadata(event).ok_or_else(|| anyhow::anyhow!("not a faction warfare event"))?;
    anyhow::ensure!(time > 0 && context.origin == FactOrigin::Natural && context.station_id.is_none()
        && [context.corporation_id, context.alliance_id, context.faction_id, context.ship_id, context.system_id]
            .iter().flatten().all(|id| *id > 0)
        && context.ship_type_id.is_none_or(|id| id > 0), "invalid faction warfare context");
    let system_id = match event {
        GameEvent::FactionWarfareComplexCaptured { char_id, site_id, dungeon_type, archetype, system_id, previous_owner, faction, .. } => {
            anyhow::ensure!([*char_id, *site_id, *dungeon_type, *archetype, *previous_owner, *faction].iter().all(|id| *id > 0)
                && previous_owner != faction, "invalid faction warfare capture");
            *system_id
        }
        GameEvent::FactionWarfareComplexDefended { char_id, site_id, dungeon_type, archetype, system_id, owner, faction, .. } => {
            anyhow::ensure!([*char_id, *site_id, *dungeon_type, *archetype, *owner, *faction].iter().all(|id| *id > 0)
                && owner == faction, "invalid faction warfare defense");
            *system_id
        }
        GameEvent::FactionWarfareMostDamageKill { char_id, loss_id, killmail_id, attacker, victim, system_id, .. } => {
            anyhow::ensure!(*char_id > 0 && *loss_id > 0 && *killmail_id > 0
                && attacker.character_id == Some(*char_id)
                && victim.character_id.is_some_and(|id| id > 0 && id != *char_id)
                && infinity_core::consts::facwar::is_combat_enemy(attacker.faction_id, victim.faction_id),
                "invalid faction warfare kill credit");
            for entity in [attacker, victim] {
                anyhow::ensure!(entity.item_id > 0 && entity.type_id > 0
                    && [entity.character_id, entity.corporation_id, entity.alliance_id, entity.faction_id]
                        .iter().flatten().all(|id| *id > 0), "invalid faction warfare combat entity");
            }
            *system_id
        }
        _ => unreachable!(),
    };
    anyhow::ensure!(system_id > 0 && context.system_id == Some(system_id), "invalid faction warfare system");
    Ok(())
}

#[cfg(all(test, feature = "tests-storage"))]
mod tests;
