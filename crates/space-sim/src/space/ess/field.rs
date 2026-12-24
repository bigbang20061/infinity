//! Spatial ESS field membership using the shared runtime-input skyline.
//! Reads sampled live hull geometry and SDE ESS DBuffs, not SQL. This source
//! deliberately ignores interdiction immunity: the ESS warp penalty is universal.
use infinity_dogma::runtime::{RuntimeProducerNamespace, RuntimeReceiverKey, RuntimeSourceKey};
use crate::space::{System, dbuff::TimedRuntimeInput};

/// Runtime producer allocation; distinct from bursts, links and abyss weather.
const ESS_FIELD_NAMESPACE: RuntimeProducerNamespace = RuntimeProducerNamespace::new(9);

pub(super) fn surface_gap(a: &crate::space::Ball, b: &crate::space::Ball) -> f64 {
    (crate::space::dist(a.pos, b.pos) - f64::from(a.radius) - f64::from(b.radius)).max(0.0)
}

impl System {
    pub(crate) fn ess_restricted(&self, ship: i64) -> bool {
        let Some(row) = self.ess.row.as_ref() else { return false; };
        let Some((ship, ess)) = self.sampled_ball(ship).zip(self.sampled_ball(row.ess_item_id)) else { return false; };
        surface_gap(&ship, &ess) <= self.ess.field_radius
    }
    fn ess_field_source(&self) -> Option<RuntimeSourceKey> {
        Some(RuntimeSourceKey { producer: ESS_FIELD_NAMESPACE, source_id: self.ess.row.as_ref()?.ess_item_id,
            incarnation: self.actor_incarnation() })
    }
    pub(super) fn ess_remove_field(&mut self, ship: i64) {
        if self.ess.field_members.remove(&ship).is_some() {
            if let Some(source) = self.ess_field_source() { self.remove_runtime_source(RuntimeReceiverKey::Ship(ship), source); }
        }
    }
    pub(super) fn ess_sample_field(&mut self) {
        let Some(source) = self.ess_field_source() else { return; };
        let mut ids = std::mem::take(&mut self.ess.scratch);
        ids.clear();
        ids.extend(self.balls().filter(|ball| self.combat_membership_generation(ball.id).is_some()).map(|ball| ball.id));
        ids.extend(self.ess.field_members.keys().copied());
        ids.sort_unstable();
        ids.dedup();
        for &id in &ids {
            let generation = self.combat_membership_generation(id);
            if generation.is_some() && self.ess_restricted(id) {
                if generation.is_some() && self.ess.field_members.get(&id).copied() != generation {
                    let inputs: Vec<_> = self.ess.dbuffs.iter().map(|&(collection_id, value)| TimedRuntimeInput {
                        receiver: RuntimeReceiverKey::Ship(id), collection_id, source, value, expires_at_ms: i64::MAX,
                    }).collect();
                    if self.land_runtime_inputs(&inputs) == inputs.len() {
                        if let Some(generation) = generation { self.ess.field_members.insert(id, generation); }
                    } else { self.remove_runtime_source(RuntimeReceiverKey::Ship(id), source); }
                }
            } else { self.ess_remove_field(id); }
        }
        self.ess.scratch = ids;
    }
}
