//! Ordinary-space connection-loss retention and one real emergency warp.
//! The client consumes the existing destiny WarpTo/SetState stream. Live fits,
//! damage, ammunition and Crimewatch remain authoritative in memory. Final
//! departure uses the shared condition/fact/bounty checkpoint, never per-tick SQL.
//! Restart discards retention timers; normal shutdown uses the existing flush.

use std::{collections::HashMap, sync::{Arc, Weak}};
use infinity_core::time;
use infinity_service::{call::{db_err, CallError}, identity::Identity};
use super::{System, World, MODE_WARP};

mod settlement;
mod loss;

/// Server emergency destination policy: one million kilometres from departure.
const DISTANCE: f64 = 1_000_000_000.0;
/// Server policy: busy movement/finite transition recheck, not a warp retry.
const BUSY_SECONDS: i64 = 1;

#[derive(Default)]
pub(super) struct State {
    residents: HashMap<i64, Resident>,
    pub(super) free_warps: HashMap<i64, u64>,
    /// One actor-turn scratch slot, consumed only by committed loss publication.
    loss_handoff: Option<(super::system::observers::BallToken, Arc<Departure>, i64)>,
}
impl State {
    pub(super) fn is_empty(&self) -> bool { self.residents.is_empty() }
}
struct Resident {
    departure: Arc<Departure>,
    until: i64,
    settling: bool,
}
struct Departure {
    identity: Identity,
    user: i64,
    system: i64,
    ship: i64,
    membership: u64,
    serial: u64,
    db: crate::db::Db,
    world: Weak<World>,
}

impl System {
    fn disconnect_current(&self, departure: &Departure) -> bool {
        self.disconnects.residents.get(&departure.ship).is_some_and(|resident|
            resident.departure.serial == departure.serial)
            && self.persistent_generation(departure.ship) == Some(departure.membership)
            && self.combat_membership_generation(departure.ship) == Some(departure.membership)
            && self.pilot_ball(departure.identity.char_id).is_some_and(|ball|
                ball.id == departure.ship && ball.owner_id == departure.identity.char_id)
    }

    fn emergency_departure(&mut self, ship: i64, membership: u64) {
        let Some(ball) = self.sampled_ball(ship) else { return };
        if ball.mode == MODE_WARP || self.interdicted(ship)
            || crate::services::effects::active_cycle::mode_locked(self, ship) { return; }
        let factor = self.with_combat_fit(ship, |fit, key, _|
            crate::services::ship::fitted_warp_factor(fit, key)).and_then(Result::ok);
        let Some(factor) = factor else { return };
        // Radially outward avoids warping towards the system's central star.
        let direction = if super::len(ball.pos) > 0.0 {
            super::scale(ball.pos, 1.0 / super::len(ball.pos))
        } else { [1.0, 0.0, 0.0] };
        let destination = super::add(ball.pos, super::scale(direction, DISTANCE));
        let arrival = self.register_warp_arrival(Box::new(move |s| {
            if s.persistent_generation(ship) == Some(membership) {
                s.command(ship, |ball, stamp, actor|
                    super::system::navigation::NavigationCommand::Stop.apply(ball, stamp, actor));
            }
        }));
        self.queue_warp(ship, factor, super::system::warp::WarpDestination::Exact(destination), Some(arrival));
        self.release_warp_arrival(arrival);
        self.after_commands(move |s| {
            if s.persistent_generation(ship) == Some(membership)
                && s.ball(ship).is_some_and(|ball| ball.mode == MODE_WARP
                    && ball.resolved_warp_endpoint() == destination) {
                s.disconnects.free_warps.insert(ship, membership);
            }
        });
    }
}

fn schedule(system: &mut System, departure: Arc<Departure>, until: i64) {
    let delay = time::ms_from_filetime_ticks((until - time::filetime_now()).max(0)) as u64;
    system.schedule(delay, move |s| deadline(s, departure));
}
fn deadline(system: &mut System, departure: Arc<Departure>) {
    if !system.disconnect_current(&departure) { return; }
    let now = time::filetime_now();
    let until = system.disconnects.residents[&departure.ship].until
        .max(crate::services::crimewatch::safe_logoff::combat_until(departure.identity.char_id));
    let busy = system.ball(departure.ship).is_some_and(|ball| ball.mode != super::MODE_STOP)
        || system.self_destructs.contains_key(&departure.ship)
        || system.combat_phase(departure.ship) != Some(super::combat::CombatPhase::Live);
    if until > now || busy {
        schedule(system, departure, until.max(now + time::filetime_ticks_from_seconds(BUSY_SECONDS)));
        return;
    }
    if let Some(resident) = system.disconnects.residents.get_mut(&departure.ship) {
        if resident.settling { return; }
        resident.settling = true;
    }
    system.defer(async move {
        if let Err(error) = settlement::settle(departure.clone()).await {
            if let Some(world) = departure.world.upgrade() {
                let system = departure.system;
                world.with(system, move |s| {
                    if s.disconnect_current(&departure) {
                        if let Some(resident) = s.disconnects.residents.get_mut(&departure.ship) { resident.settling = false; }
                    }
                }).await;
            }
            tracing::warn!(?error, "disconnected ship checkpoint failed; hull retained");
        }
    });
}

/// Return before any cold reconciliation. The physical ship lock serializes
/// reconnect against the final checkpoint, and the actor atomically cancels it.
pub(crate) async fn reclaim(world: &World, character: i64, ship: i64, system: i64) -> Result<bool, CallError> {
    let _ship = world.lock_ship(ship).await;
    world.with(system, move |s| {
        let Some(resident) = s.disconnects.residents.get(&ship) else { return Ok(false) };
        if resident.departure.identity.char_id != character || !s.disconnect_current(&resident.departure) { return Ok(false); }
        if s.combat_phase(ship) != Some(super::combat::CombatPhase::Live) {
            return Err(CallError::Internal(anyhow::anyhow!("disconnected hull loss in progress")));
        }
        s.disconnects.residents.remove(&ship);
        s.rebind_retained_pilot(character, ship);
        Ok(true)
    }).await.unwrap_or(Ok(false))
}

/// Detach only an ordinary, current real hull. Safe completion, station and
/// Abyss departures must continue through their existing presence paths.
pub(crate) async fn retain(identity: Identity, user: i64, session: i64, world: &Arc<World>,
    chat: &crate::chat::Hub, client: i64) -> Result<bool, CallError> {
    let (Some(system), Some(ship)) = (identity.system_id, identity.ship_id) else { return Ok(false) };
    if identity.station_id.is_some() { return Ok(false); }
    let _ship = world.lock_ship(ship).await;
    let expected = world.online_session(identity.char_id);
    if !expected.as_ref().is_some_and(|live| live.session_id == session && live.user_id == Some(user)) { return Ok(false); }
    let db = world.db().clone();
    let weak = Arc::downgrade(world);
    let admitted = world.with(system, move |s| {
        if s.abyssal.is_some() || s.abyssal_arrivals.contains_key(&ship)
            || !s.combat_session_current(identity.char_id, expected.as_ref())
            || !s.pilot_ball(identity.char_id).is_some_and(|ball| ball.id == ship && ball.owner_id == identity.char_id)
            || s.combat_phase(ship) != Some(super::combat::CombatPhase::Live) { return false; }
        let Some(membership) = s.persistent_generation(ship) else { return false };
        if s.combat_membership_generation(ship) != Some(membership) { return false; }
        let departure = Arc::new(Departure { identity, user, system, ship, membership,
            serial: super::targeting::next_generation(), db, world: weak });
        let until = (time::filetime_now() + time::filetime_ticks_from_seconds(
            infinity_config::game().safe_logoff.abrupt_disconnect_seconds))
            .max(crate::services::crimewatch::safe_logoff::combat_until(identity.char_id));
        s.abort_safe_logoff(ship, super::safe_logoff::Reason::Session);
        s.retain_self_destruct(ship);
        s.ess_departure(ship);
        s.detach_retained_binding(identity.char_id, ship);
        if !s.ball(ship).is_some_and(|ball| ball.mode == MODE_WARP) {
            s.command(ship, |ball, stamp, actor|
                super::system::navigation::NavigationCommand::Stop.apply(ball, stamp, actor));
        }
        s.disconnects.residents.insert(ship, Resident { departure: departure.clone(), until, settling: false });
        s.emergency_departure(ship, membership);
        schedule(s, departure, until);
        true
    }).await.unwrap_or(false);
    if admitted {
        crate::services::presence::detach_retained(&identity, session, client, world, chat).await?;
    }
    Ok(admitted)
}

fn rearm(system: &mut System, departure: Arc<Departure>) {
    if !system.disconnect_current(&departure) { return; }
    if let Some(resident) = system.disconnects.residents.get_mut(&departure.ship) { resident.settling = false; }
    schedule(system, departure, time::filetime_now() + time::filetime_ticks_from_seconds(BUSY_SECONDS));
}
