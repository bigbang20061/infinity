//! Clamp before combat fact reservation; only an accepted crossing queues work.
use super::{Condition, INTERBUS, Office, POCO, REINFORCED, System, customs};
use infinity_core::consts::dogma::{ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE, ATTR_SHIELD_CHARGE};
use infinity_service::call::{CallError, db_err};
use infinity_storage::{Executor, dao::items::dogma};

pub(super) const THRESHOLD: f64 = 0.25;
const ATTRIBUTES: [i32; 3] = [ATTR_SHIELD_CHARGE, ATTR_ARMOR_DAMAGE, ATTR_HULL_DAMAGE];

/// The first reinforced snapshot is durable in the same transaction as the
/// deadline. Offline recharge starts at the deadline, not at the hit.
pub(crate) async fn save_condition(tx: &(impl Executor + ?Sized), row: &Office, hp: &Condition) -> Result<(), CallError> {
    let values = [hp.now[0], hp.stats.max[1] - hp.now[1], hp.stats.max[2] - hp.now[2]];
    let snapshot = (row.item_id, values, row.due.unwrap_or(hp.shield_at));
    let saved = dogma::save_conditions(tx, row.system_id, &ATTRIBUTES, &[snapshot]).await.map_err(db_err)?;
    if saved.is_empty() { return Err(db_err(anyhow::anyhow!("missing reinforced orbital"))); }
    Ok(())
}

pub(crate) async fn reset_condition(tx: &(impl Executor + ?Sized), item: i64) -> Result<(), CallError> {
    for attr in ATTRIBUTES { dogma::clear_override(tx, item, attr).await.map_err(db_err)?; }
    Ok(())
}

impl System {
    pub(crate) fn customs_deadline(&self, id: i64) -> Option<i64> {
        self.customs.rows.get(&id).filter(|r| r.state == REINFORCED)?.due
    }

    pub(crate) fn customs_shield_frozen(&self, id: i64) -> bool {
        self.customs.entering.contains(&id) || self.customs_deadline(id).is_some()
    }

    pub(crate) fn customs_damage_immune(&self, id: i64) -> bool {
        self.customs.rows.get(&id).is_some_and(|row| row.type_id == INTERBUS || self.customs_shield_frozen(id))
            || self.customs.replacing.as_ref().is_some_and(|(item, lease)| *item==id && lease.strong_count()>0)
    }

    pub(crate) fn customs_clamp_plan(&self, id: i64, old: [f64; 3], hp: &mut Condition,
        layers: &mut [f64; 3], armor: &mut [f64; 4]) {
        let floor = hp.stats.max[0] * THRESHOLD;
        if old[0] > floor && hp.now[0] <= floor && self.customs.rows.get(&id).is_some_and(|r| r.type_id == POCO) {
            hp.now = [floor, old[1], old[2]];
            *layers = [old[0] - floor, 0.0, 0.0];
            *armor = [0.0; 4];
        }
    }

    pub(crate) fn customs_hit(&mut self, id: i64, old: [f64; 3], new: [f64; 3], at: i64) {
        if !self.customs.rows.get(&id).is_some_and(|row| row.type_id == POCO) { return; }
        let Some(hp) = self.actor_combat.get(&id).and_then(|r| r.health.single()) else { return; };
        let floor = hp.stats.max[0] * THRESHOLD;
        if old[0] <= floor || new[0] > floor || self.customs_shield_frozen(id) { return; }
        let condition = hp.clone();
        self.persist_customs_crossing(id, at, condition, 1_000);
    }

    // The accepted hit cannot be undone. Keep its original time and immunity
    // while this one transition is pending; another hit at exactly 25% would
    // not be a new crossing. Committed publication or removal clears entering.
    fn persist_customs_crossing(&mut self, id: i64, at: i64, condition: Condition, delay_ms: u64) {
        let Some(world) = self.combat_world() else { return; };
        self.customs.entering.insert(id);
        let system = self.system_id();
        self.defer(async move {
            let result = match world.lock_condition_snapshot(system).await {
                Ok(_snapshot) => customs::enter_reinforced(&world, id, at, condition.clone()).await,
                Err(error) => Err(error),
            };
            if let Err(error) = result {
                tracing::warn!(id, ?error, delay_ms, "orbital reinforcement pending");
                world.with(system, move |s| {
                    if s.customs.entering.contains(&id) {
                        s.schedule(delay_ms, move |s| {
                            if s.customs.entering.contains(&id) {
                                s.persist_customs_crossing(id, at, condition, (delay_ms * 2).min(60_000));
                            }
                        });
                    }
                }).await;
            }
        });
    }
}
