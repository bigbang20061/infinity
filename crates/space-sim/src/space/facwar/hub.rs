//! Real infrastructure-hub damage admission and one atomic occupation terminal.
//! Client occupation/victory state is published by the shared FW operations.
//! The hub keeps its durable item identity across faction-type reconstruction;
//! ordinary ship loss, loot and wreck settlement never owns this structure.
use super::*;
/// Server occupation policy: capture occurs at one percent remaining structure.
const CAPTURE_HULL_FRACTION: f64 = 0.01;

pub(crate) struct Hub {
    pub(crate) id: i64,
    pub(crate) owner: i64,
    pub(crate) attacker: i64,
    pub(crate) vp: i64,
    pub(crate) pending: bool,
    pub(crate) db: crate::db::Db,
    pub(crate) world: std::sync::Weak<crate::space::World>,
    pub(crate) policy: Arc<Definitions>,
    pub(crate) generation: i64,
    pub(crate) saved_health: [f64; 3],
}

impl System {
    pub(crate) fn facwar_install_hub(&mut self, row: infinity_storage::dao::facwar::complexes::Hub, owner: i64, attacker: i64, vp: i64,
        db: crate::db::Db, world: std::sync::Weak<crate::space::World>, policy: Arc<Definitions>) {
        self.facwar_state.hub = Some(Hub { id: row.item_id, owner, attacker, vp, pending: false, db, world, policy,
            generation: row.generation, saved_health: row.health });
    }
    pub(crate) fn facwar_loaded(&self) -> bool { self.facwar_state.hub.is_some() }
    pub(crate) fn facwar_occupation(&mut self, owner: i64, vp: i64) {
        if let Some(hub) = self.facwar_state.hub.as_mut() { hub.owner = owner; hub.vp = vp; }
    }
    /// None means this target is not a faction-warfare hub.
    pub(crate) fn facwar_damage_allowed(&self, target: i64, faction: Option<i64>) -> Option<bool> {
        let hub = self.facwar_state.hub.as_ref().filter(|hub| hub.id == target)?;
        Some(!hub.pending && hub.vp >= hub.policy.vulnerability_vp && faction == Some(hub.attacker))
    }
    /// Called before ordinary lethal handling; returns true when FW owns terminal.
    pub(crate) fn facwar_hub_hit(&mut self, target: i64, faction: Option<i64>, remaining_hull_fraction: f64) -> bool {
        let system = self.system_id();
        let Some(hub) = self.facwar_state.hub.as_mut().filter(|hub| hub.id == target) else { return false };
        if hub.pending { return true; }
        if !remaining_hull_fraction.is_finite() || remaining_hull_fraction > CAPTURE_HULL_FRACTION { return false; }
        if hub.vp < hub.policy.vulnerability_vp || faction != Some(hub.attacker) { return false; }
        hub.pending = true;
        let input = crate::services::facwar::complexes::HubCapture { system_id: system,
            expected_owner: hub.owner, attacker_faction: hub.attacker, remaining_hull_fraction, occurred_at: filetime_now() };
        let (db, weak, policy) = (hub.db.clone(), hub.world.clone(), hub.policy.clone());
        self.defer(async move { if let Some(world) = weak.upgrade() {
            if let Err(error) = crate::services::exploration::facwar::capture_hub(&db, &world, policy, input).await {
                tracing::warn!(system, ?error, "FW hub capture failed");
                world.post(system, move |actor| actor.facwar_hub_release(target));
            }
        } });
        true
    }
    pub(crate) fn facwar_hub_release(&mut self, id: i64) {
        if let Some(hub) = self.facwar_state.hub.as_mut().filter(|hub| hub.id == id) { hub.pending = false; }
    }
}
