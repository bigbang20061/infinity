//! Fighter launch and order rules for player-owned force fields. Admission
//! follows the live carrier, never the affiliation cached on a fighter ball.
use super::abilities::{Order, Target};
use crate::space::{Ball, System, MODE_WARP, combat::CombatPhase};
use infinity_core::{consts::dogma::*, vector::V3};

impl System {
    pub(crate) fn fighter_launch_site(&self, ship: i64, owner: i64) -> Option<(V3, bool)> {
        let ball = self.pilot_ball(owner)?;
        if ball.id != ship || ball.char_id != Some(owner) || ball.mode == MODE_WARP || ball.cloak != 0 { return None; }
        let pos = ball.position_at(self.now_ms());
        if !pos.iter().all(|value| value.is_finite()) { return None; }
        Some((pos, self.inside_force_field(pos).is_some()))
    }

    pub(in crate::space) fn fighter_field_parent(&self, id: i64) -> Option<i64> {
        let control = self.control_snapshot(id)?;
        let parent = control.controller?;
        let owner = control.controller_owner?;
        let (squadron, _, membership) = self.installed_squadron(id)?;
        let craft = squadron.identity()?;
        if membership != control.membership || control.owner != owner || craft.owner != owner
            || craft.controller_ship != Some(parent) || craft.controller_character != Some(owner)
            || squadron.live() == 0 || self.combat_phase(parent) != Some(CombatPhase::Live) { return None; }
        let pilot = self.pilot_ball(owner)?;
        if pilot.id != parent || pilot.owner_id != owner || pilot.char_id != Some(owner) { return None; }
        let session = self.registry.online_session(owner)?;
        (session.ship_id == Some(parent) && session.system_id == Some(self.id)
            && session.station_id.is_none()).then_some(parent)
    }

    /// Retire sustained projections even when only the carrier entered.
    pub(in crate::space) fn stop_field_fighter_orders(&mut self, id: i64) {
        let Some((squadron, _, _)) = self.installed_squadron(id) else { return };
        let Some(ball) = self.ball(id) else { return };
        let blocked = squadron.orders.each_ref().map(|slot| slot.as_ref()
            .filter(|order| !order.field_permits(self, ball)).map(|order| order.fence));
        for fence in blocked.into_iter().flatten() { self.stop_fighter_order(fence); }
    }
}

#[cfg(all(test, feature = "tests-space"))]
mod tests;

fn mobility(effect: i32) -> bool {
    matches!(effect, EFFECT_EXCLUDED_6440 | EFFECT_EXCLUDED_6441
        | EFFECT_EXCLUDED_6439 | EFFECT_EXCLUDED_6442)
}

fn permits_inside(effect: i32, allow: Option<bool>) -> bool {
    mobility(effect) && allow != Some(false)
}

impl Order {
    pub(crate) fn mobility(&self) -> bool { mobility(self.spec().effect_id) }

    // fighters/storages.py exposes allowInForceField. Absent flags allow only
    // the non-hostile mobility/self-defense family, not offensive effects.
    pub(super) fn field_permits(&self, system: &System, source: &Ball) -> bool {
        let unrestricted = permits_inside(self.spec().effect_id, self.spec().allow_in_force_field);
        if !unrestricted && (system.inside_force_field(source.pos).is_some()
            || system.inside_force_field_ball(self.fence.controller).is_some()) { return false; }
        match self.target {
            Target::Item(id) => !system.force_field_protected(id),
            Target::Point(point) => unrestricted || system.inside_force_field(point).is_none(),
            Target::SelfOnly => true,
        }
    }
}
