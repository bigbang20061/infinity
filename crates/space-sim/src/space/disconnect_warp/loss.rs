//! Same-actor handoff of an offline pilot after the existing committed loss.
//! The ordinary loss publisher creates the replacement; this module never
//! creates assets or queries storage. A single scratch slot is consumed in
//! that publication turn, or discarded by its ordered cleanup action.
use super::*;
use crate::space::system::observers::BallToken;

impl System {
    pub(crate) fn disconnect_scene_exit(&mut self, ship: i64) {
        self.disconnects.free_warps.remove(&ship);
        let Some(resident) = self.disconnects.residents.remove(&ship) else { return };
        let departure = resident.departure;
        if !matches!(self.combat_phase(ship), Some(super::super::combat::CombatPhase::Dying { .. }))
            || self.persistent_generation(ship) != Some(departure.membership)
            || self.combat_membership_generation(ship) != Some(departure.membership)
            || self.registry.online_session(departure.identity.char_id).is_some()
            || !self.pilot_ball(departure.identity.char_id).is_some_and(|ball|
                ball.id == ship && ball.owner_id == departure.identity.char_id) { return; }
        let Some(token) = self.capture_ball(ship) else { return };
        self.disconnects.loss_handoff = Some((token, departure, resident.until));
        // Home/body losses publish no in-space successor. This bounded scratch
        // is never a recovery registry and cannot survive that actor action prefix.
        self.after_commands(move |s| {
            if s.disconnects.loss_handoff.as_ref().is_some_and(|(old, _, _)| *old == token) {
                s.disconnects.loss_handoff = None;
            }
        });
    }

    pub(crate) fn inherit_disconnect_loss(&mut self, departed: BallToken, ship: i64, offline: bool) {
        let Some((old, previous, until)) = self.disconnects.loss_handoff.take() else { return };
        if !offline || old != departed || previous.ship != departed.id()
            || self.registry.online_session(previous.identity.char_id).is_some()
            || self.disconnects.residents.contains_key(&ship)
            || !self.pilot_ball(previous.identity.char_id).is_some_and(|ball|
                ball.id == ship && ball.owner_id == previous.identity.char_id) { return; }
        // PreparedShip installs condition immediately after add_loss_replacement
        // returns. Its persistent membership already exists; the first mailbox
        // turn and the queued emergency command see the completed installation.
        let Some(membership) = self.persistent_generation(ship) else { return };
        let identity = Identity { ship_id: Some(ship), system_id: Some(self.system_id()), ..previous.identity };
        let departure = Arc::new(Departure { identity, user: previous.user, system: self.system_id(), ship,
            membership, serial: super::super::targeting::next_generation(), db: previous.db.clone(), world: previous.world.clone() });
        let until = until.max(time::filetime_now() + time::filetime_ticks_from_seconds(
            infinity_config::game().safe_logoff.abrupt_disconnect_seconds))
            .max(crate::services::crimewatch::safe_logoff::combat_until(identity.char_id));
        self.disconnects.residents.insert(ship, Resident { departure: departure.clone(), until, settling: false });
        schedule(self, departure.clone(), until);
        self.after_commands(move |s| {
            if s.disconnect_current(&departure) && s.registry.online_session(identity.char_id).is_none() {
                s.emergency_departure(ship, membership);
            }
        });
    }
}
