//! Hostile-militia most-damage credit in the unique physical loss transaction.
//! Mirrors facWarMgr daily kill totals and the faction-supremacy achievement;
//! reads accepted contribution identities and the destruction-time victim,
//! and writes game.fw_statistics plus the
//! canonical outbox. No current membership lookup, warzone restriction or
//! final-blow qualification is used; capsules remain eligible.

use std::collections::BTreeMap;
use infinity_core::{consts::facwar::is_combat_enemy, time::filetime_day_start};
use infinity_service::{call::{CallError, db_err}, facts::FactOrigin};
use infinity_storage::{Executor, dao::facwar::statistics};
use crate::{db::outbox::{Outbox, SourceKey}, lua::events::{GameEvent, combat::most_damage}, space::combat::ContributionEntry};

/// The loss's guarded physical terminal is the idempotency authority for both
/// counters and events. This helper must never be called by a replay consumer.
pub(super) async fn settle<E>(
    ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, loss: &GameEvent,
    contributions: &[ContributionEntry],
) -> Result<(), CallError> {
    let GameEvent::LossSettled { char_id: victim_id, loss_id, killmail_id, victim,
        context: loss_context, occurred_at, participants, .. } = loss else { return Ok(()); };
    if loss_context.origin != FactOrigin::Natural { return Ok(()); }
    let winners = most_damage::players(participants, *victim_id).map_err(CallError::Internal)?;
    let mut counters = BTreeMap::<(i64, i64, i64), i64>::new();
    for char_id in winners {
        let Some(entry) = contributions.iter().find(|entry| entry.attacker_id == char_id) else { continue; };
        let attacker = entry.entity;
        let mut context = entry.context;
        if !is_combat_enemy(attacker.faction_id, victim.faction_id) { continue; }
        // Same accepted contribution identity as PlayerKillCredited, including
        // departed/offline winners; never reinterpret it as current membership.
        context.origin = context.origin.combine(loss_context.origin);
        if context.origin != FactOrigin::Natural { continue; }
        let faction = attacker.faction_id.expect("hostile militia pair has factions");
        for (kind, owner) in [(statistics::CHARACTER, Some(char_id)),
            (statistics::CORPORATION, context.corporation_id), (statistics::ALLIANCE, context.alliance_id)] {
            if let Some(owner) = owner { *counters.entry((kind, owner, faction)).or_default() += 1; }
        }
        outbox.event_from(SourceKey::canonical("FactionWarfareMostDamageKill", format!("{loss_id}:{char_id}"), 0),
            GameEvent::FactionWarfareMostDamageKill { char_id, loss_id: *loss_id, killmail_id: *killmail_id,
                attacker, victim: *victim, system_id: loss_context.system_id.expect("physical loss has a system"),
                occurred_at: *occurred_at, context });
    }
    let day = filetime_day_start(*occurred_at);
    for ((kind, owner, faction), kills) in counters {
        statistics::add(ex, day, kind, owner, faction, kills, 0).await.map_err(db_err)?;
    }
    Ok(())
}

#[cfg(all(test, feature = "tests-ships"))]
mod tests;
