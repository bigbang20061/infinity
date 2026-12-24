//! Reusable system update/flip authority and post-commit state notifications.
//! Uses guarded fw_systems updates; callers supply earned scores, not capture producers.
use crate::{db::Db, space::World};
use infinity_sde::Sde;
use infinity_service::call::{db_err, notify_error, CallError};
use infinity_storage::{Executor, dao::facwar::systems::{self, System}};
use infinity_core::messages::faction_warfare as text;
use super::occupation;
/// A transaction-owned result; publish only after its enclosing transaction commits.
pub struct Update {
    occupations: Vec<(i64, marshal::Value)>, victory: Option<(i64, marshal::Value)>,
    vulnerability: Option<(i64, i64, bool)>,
    resident: (i64, i64, i64),
}
pub async fn update_in(ex: &(impl Executor + ?Sized), sde: &Sde, expected: &System, next: System) -> Result<Update, CallError> {
    let zone = sde.facwar.warzone(next.system_id).ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
    if expected.system_id != next.system_id || !(zone.factions.contains(&next.occupier_id) || zone.pirate == next.occupier_id) || next.vp_score < 0 || next.vp_threshold <= 0 || next.system_lp < 0 { return Err(notify_error(text::INVALID_REQUEST)); }
    // The lowest system row serializes neighboring flips and their adjacency snapshot.
    let first = sde.facwar.warzones().flat_map(|z| z.systems.iter()).min().copied().ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
    systems::lock(ex, first).await.map_err(db_err)?.ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
    let mut rows = occupation::snapshot(ex).await.map_err(db_err)?;
    if !systems::update(ex, expected, &next).await.map_err(db_err)? { return Err(notify_error(text::MEMBERSHIP_CHANGED)); }
    let before_frontlines = occupation::frontlines(sde, &rows);
    let system = next.system_id;
    let victory = (expected.vp_score != next.vp_score || expected.vp_threshold != next.vp_threshold || expected.occupier_id != next.occupier_id).then(|| (system, occupation::victory(&next)));
    let was_vulnerable = expected.vp_score >= expected.vp_threshold;
    let vulnerable = next.vp_score >= next.vp_threshold;
    let vulnerability = (was_vulnerable != vulnerable).then(|| {
        let attacker = zone.factions.iter().copied().find(|&faction| faction != expected.occupier_id).unwrap_or(expected.occupier_id);
        (system, attacker, vulnerable)
    });
    let resident = (next.system_id, next.occupier_id, next.vp_score);
    let old = rows.insert(system, next).ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
    let after_frontlines = occupation::frontlines(sde, &rows);
    let occupations = rows.values().filter_map(|row| {
        let before = if row.system_id == system { &old } else { row };
        let adjacency = occupation::adjacency(sde, &after_frontlines, row.system_id);
        if before.occupier_id == row.occupier_id && before.date_taken == row.date_taken
            && occupation::adjacency(sde, &before_frontlines, row.system_id) == adjacency { return None; }
        Some((row.system_id, occupation::occupation_row(sde, row, adjacency)))
    }).collect();
    Ok(Update { occupations, victory, vulnerability, resident })
}
pub fn publish(world: &World, _sde: &Sde, update: Update) {
    let (system, owner, vp) = update.resident;
    // Queue coherent damage admission before notices let players issue a new hit.
    world.post(system, move |actor| actor.facwar_occupation(owner, vp));
    let pilots = world.online_pilots();
    if let Some((system, attacker, vulnerable)) = update.vulnerability {
        let notification = if vulnerable { "OnFacWarBunkerVulnerable" } else { "OnFacWarBunkerNonVulnerable" };
        for pilot in world.online_sessions().into_iter().filter(|pilot| pilot.system_id == Some(system)) {
            world.notify_pilot(pilot.character_id, notification, vec![marshal::Value::Int(attacker)]);
        }
    }
    for (system, state) in update.occupations {
        for &character in &pilots { world.notify_pilot(character, "OnWarzoneOccupationStateUpdated", vec![marshal::Value::Int(system), state.clone()]); }
    }
    if let Some((system, state)) = update.victory {
        for character in pilots { world.notify_pilot(character, "OnVictoryPointStateUpdated", vec![marshal::Value::Int(system), state.clone()]); }
    }
}
pub async fn update(db: &Db, world: &World, expected: &System, next: System) -> Result<(), CallError> {
    let sde = world.sde().clone();
    db.transaction(|tx, _: &mut crate::db::outbox::Outbox| { let next = next.clone(); let expected = expected.clone(); let sde = sde.clone(); Box::pin(async move { update_in(tx, &sde, &expected, next).await }) }, |change, _| std::future::ready({ publish(world, world.sde(), change); Ok(()) })).await
}
