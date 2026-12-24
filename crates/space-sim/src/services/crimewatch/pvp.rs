//! Durable PvP floors for explicit filament cohort travel.
//! Mirrors the PvP timer consumed by
//! `eve/client/script/ui/services/crimewatchSvc.py`; FILETIME floors live in
//! `game.characters.pvp_until`. The caller extends them in the same transaction
//! as every participant's movement and publishes only its committed return
//! values. Login state restores them into the existing character timer engine.
//! Ordinary combat remains transient: this module adds no combat writes,
//! scheduler, polling or independent timer state.

use super::{control::TimerKind, timers, state};
use crate::{db::outbox::Outbox, space::World};
use infinity_core::{messages, time::{filetime_deadline_from_seconds_saturating, filetime_now}};
use infinity_service::call::{db_err, notify_error, CallError};
use infinity_storage::{dao::characters::crimewatch, Executor};
use std::sync::Arc;

/// Current resident PvP deadline for an actor-turn admission; no database read.
pub(crate) fn deadline(character: i64) -> Option<i64> {
    let now = filetime_now();
    state().pilots.get(&character).map(|pilot| pilot.pvp_until).filter(|until| *until > now)
}

/// Extend every participant in ascending character order inside the cohort's
/// movement transaction. The receipt belongs to this attempt and must leave
/// through the transaction result, never a shared cache. No memory changes or
/// client notifications occur until `pvp_publish` receives the committed receipt.
/// Filaments without an explicit PvP duration must not call this function.
pub(crate) async fn pvp_extend_in(
    tx: &(impl Executor + ?Sized), _outbox: &mut Outbox,
    characters: &[i64], duration_seconds: i64,
) -> Result<Vec<(i64, i64)>, CallError> {
    if duration_seconds <= 0 {
        return Err(notify_error(messages::crimewatch::DURATION_INVALID));
    }
    let deadline = filetime_deadline_from_seconds_saturating(filetime_now(), duration_seconds);
    let mut characters = characters.to_vec();
    characters.sort_unstable();
    characters.dedup();
    let mut deadlines = Vec::with_capacity(characters.len());
    for character in characters {
        let live = state().pilots.get(&character).map(|p| p.pvp_until).unwrap_or(0);
        let until = crimewatch::extend_pvp(tx, character, deadline.max(live)).await.map_err(db_err)?
            .ok_or_else(|| notify_error(messages::crimewatch::CHARACTER_UNAVAILABLE))?;
        deadlines.push((character, until));
    }
    Ok(deadlines)
}

/// Publish committed cohort deadlines, or a persisted login floor, through
/// the sole existing expiry engine. A longer live combat timer is preserved.
pub(crate) fn pvp_publish(world: &Arc<World>, deadlines: &[(i64, i64)]) {
    let now = filetime_now();
    for &(character, deadline) in deadlines {
        if deadline > now {
            timers::activate(world, character, TimerKind::Pvp, deadline, true);
        }
    }
}
