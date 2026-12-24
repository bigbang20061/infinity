//! Apply starbase shield transitions on the owning actor, before impacts.
//! Harmonics travel in the native Destiny ball, not the slim item. Refresh
//! only the visible wire representation; keep the server incarnation intact.
use super::*;
use crate::services::combat::{jamming, targeting_charges};

impl System {
    pub(in crate::space) fn field_permits_order(&self, drone: i64, controller: i64, order: drone::DroneOrder) -> bool {
        let drone::DroneOrder::Engage(target) = order else { return true };
        !self.force_field_blocks(controller, target) && !self.force_field_protected(drone)
    }

    pub(in crate::space) fn field_entry(&mut self, id: i64) {
        targeting_charges::field_entry(self, id);
        jamming::field_entry(self, id);
        self.stop_field_projections(id);
        let engaged: Vec<_> = self.drones().filter(|d| {
            matches!(d.order(), drone::DroneOrder::Engage(_))
                && (d.target() == Some(id) || d.controller() == Some(id) || d.id() == id)
        }).map(|d| (d.id(), d.order_generation())).collect();
        for (drone, generation) in engaged {
            self.remove_projections_from(drone);
            self.drone_idle(drone, generation);
        }
        crate::services::effects::breacher::remove_ball(self, id);
    }

    pub(in crate::space) fn field_harmonic_changed(&mut self, id: i64) {
        let Some(token) = self.capture_ball(id) else { return };
        if !self.scene_ready(token) || self.observers.is_empty() { return; }
        let stamp = self.current_time;
        let add = tick::add_balls_batch(stamp, self, &[token], collision::enabled());
        self.publish_destiny(id, |stamp| vec![tick::remove_balls_event(stamp, &[id]), add]);
    }
}
