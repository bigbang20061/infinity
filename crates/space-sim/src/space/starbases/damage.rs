//! Actor-side POS damage. Ordinary HP changes are checkpointed; tower
//! reinforcement, loss and alert boundaries use ordered committed projections.
//! Shield hardeners use SDE effect 105 and dogma's penalized multiplication.
use super::*;
use crate::{services::{combat::{ATTR_HP, ATTR_RESONANCE, damage::DamageSource,
    groups_health::{Condition, ShipStats}}, starbases::{self, ALERT_INTERVAL, TowerHit}},
    space::combat::absorption::absorb_preserving_overdamage};
use infinity_core::{consts::dogma::operations::OP_POST_MUL, time::now_ms};
use std::collections::{HashSet, VecDeque};

#[derive(Default)]
pub(super) struct Damage {
    dirty: HashMap<i64, [f64; 3]>,
    busy: HashSet<i64>,
    waiting: HashMap<i64, VecDeque<Impact>>,
}

#[derive(Clone, Copy)]
struct Impact {
    raw: [f64; 4],
    flat: bool,
    lethal: bool,
    aggressor: i64,
    corp: i64,
    alliance: Option<i64>,
    ship: Option<i32>,
    weapon: Option<i32>,
}

impl Damage {
    pub(super) fn remove(&mut self, id: i64) {
        self.dirty.remove(&id);
        self.busy.remove(&id);
        self.waiting.remove(&id);
    }
    pub(super) fn busy(&self, id: i64) -> bool { self.busy.contains(&id) || self.waiting.contains_key(&id) }
    pub(super) fn pending_hp(&self, id: i64) -> Option<[f64; 3]> { self.dirty.get(&id).copied() }
}

impl System {
    pub(crate) fn starbase_target(&self, id: i64) -> bool {
        self.starbases.live.contains_key(&id) || self.starbases.facilities.contains_key(&id)
    }

    pub(crate) fn starbases_pending(&self) -> bool {
        let d = &self.starbases.damage;
        !d.dirty.is_empty() || !d.busy.is_empty() || !d.waiting.is_empty()
    }

    pub(super) fn dirty_starbase(&mut self, id: i64, hp: [f64; 3]) {
        if let Some(r) = self.starbases.live.get_mut(&id) { r.hp = hp; }
        if let Some(f) = self.starbases.facilities.get_mut(&id) { f.hp = hp; }
        self.starbases.damage.dirty.insert(id, hp);
        self.set_health(id, hp);
    }

    // Each online source occurs once by facility ID. Rebuild from the active
    // set on demand, never from the previous effective value.
    pub(super) fn harden(&self, tower: i64, shield: &mut [f64; 4]) {
        let mut counts = [0usize; 4];
        for f in self.starbases.facilities.values().filter(|f| self.facility_online(f, tower)) {
            // SDE hardeners in combat damage order: EM, thermal, kinetic, explosive.
            match f.type_id {
                17187 => counts[0] += 1, 17186 => counts[1] += 1,
                17184 => counts[2] += 1, 17185 => counts[3] += 1, _ => {}
            }
        }
        for (resonance, count) in shield.iter_mut().zip(counts) {
            if count == 0 { continue; }
            let modifiers = vec![(OP_POST_MUL, 0.75, true); count];
            *resonance = infinity_dogma::apply(*resonance, &modifiers);
        }
    }

    fn after_impact(&self, ball: &Ball, impact: Impact) -> Option<[f64; 3]> {
        if impact.lethal { return Some([0.0; 3]); }
        let ty = self.sde()?.types.get(ball.type_id)?;
        let max = ATTR_HP.map(|attr| ty.fit_attribute(attr).unwrap_or_default());
        if max[2] <= 0.0 { return None; }
        let mut resonance = [[1.0; 4]; 3];
        if !impact.flat {
            resonance = ATTR_RESONANCE.map(|layer| layer.map(|attr| ty.fit_attribute(attr).unwrap_or(1.0)));
            if self.starbases.live.contains_key(&ball.id) { self.harden(ball.id, &mut resonance[0]); }
        }
        let mut condition = Condition {
            stats: ShipStats { max, resonance, shield_tau_ms: 0.0, shield_uniformity: 1.0 },
            now: std::array::from_fn(|i| max[i] * ball.health[i]), shield_at: self.now_ms(),
        };
        let absorbed = absorb_preserving_overdamage(&mut condition, impact.raw);
        Some(std::array::from_fn(|i| if absorbed.layers[i] > 0.0 {
            (condition.now[i] / max[i]).clamp(0.0, 1.0)
        } else { ball.health[i] }))
    }

    pub(crate) fn starbase_damage(&mut self, target: i64, raw: [f64; 4], flat: bool,
        source: &DamageSource, force_loss: bool) -> bool {
        if !self.starbase_target(target) { return false; }
        let attacker = source.source_ship_id.or(source.attacker_ball_id).and_then(|id| self.ball(id));
        if attacker.is_some_and(|b| self.force_field_protected(b.id)) || self.force_field_protected(target) {
            return true;
        }
        let impact = Impact { raw, flat, lethal: force_loss,
            aggressor: source.attacker_id.or_else(|| attacker.and_then(|b| b.char_id)).filter(|&id| id > 0).unwrap_or(-1),
            corp: attacker.map_or(-1, |b| b.corp_id),
            alliance: attacker.map(|b| b.alliance_id).filter(|&a| a > 0),
            ship: source.source_ship_type,
            weapon: source.weapon_type_id,
        };
        if self.starbases.damage.busy(target) {
            self.starbases.damage.waiting.entry(target).or_default().push_back(impact);
        } else { self.apply_impact(target, impact); }
        true
    }

    fn apply_impact(&mut self, id: i64, impact: Impact) {
        let Some(ball) = self.ball(id) else { return };
        let before = ball.health;
        if before[2] <= 0.0 || self.force_field_protected(id)
            || self.starbases.live.get(&id).is_some_and(|r| r.pos_state == 3) { return; }
        let Some(after) = self.after_impact(ball, impact) else { return };
        if before == after { return; }
        if let Some(tower) = self.starbases.live.get(&id) {
            let crosses = tower.pos_state == 4 && before[0] > 0.25 && after[0] <= 0.25;
            if crosses || after[2] <= 0.0 || tower.alert_ms.is_none_or(|t| now_ms() - t >= ALERT_INTERVAL) {
                self.submit_tower(TowerHit { item_id: id, version: tower.version, before, after,
                    aggressor: impact.aggressor, corp: impact.corp, alliance: impact.alliance,
                    ship: impact.ship, weapon: impact.weapon }, Some(impact));
                return;
            }
        }
        self.dirty_starbase(id, after);
        if after[2] == 0.0 { self.submit_facility(id, after); }
    }

    pub(crate) fn flush_starbases(&mut self) {
        let pending = self.starbases.damage.waiting.keys().copied().collect::<Vec<_>>();
        for id in pending { self.resume_impacts(id); }
        let dirty = self.starbases.damage.dirty.keys().copied().collect::<Vec<_>>();
        for id in dirty {
            if self.starbases.damage.busy(id) { continue; }
            let hp = self.starbases.damage.dirty[&id];
            if let Some(row) = self.starbases.live.get(&id) {
                self.submit_tower(TowerHit { item_id: id, version: row.version, before: hp, after: hp,
                    aggressor: 0, corp: 0, alliance: None, ship: None, weapon: None }, None);
            } else { self.submit_facility(id, hp); }
        }
    }

    fn resume_impacts(&mut self, id: i64) {
        if self.starbases.damage.busy.contains(&id) { return; }
        let Some(mut pending) = self.starbases.damage.waiting.remove(&id) else { return };
        while let Some(impact) = pending.pop_front() {
            self.apply_impact(id, impact);
            if self.starbases.damage.busy(id) {
                if !pending.is_empty() { self.starbases.damage.waiting.entry(id).or_default().append(&mut pending); }
                break;
            }
        }
    }

    fn submit_tower(&mut self, hit: TowerHit, impact: Option<Impact>) {
        let id = hit.item_id;
        let Some(world) = self.world.upgrade() else {
            if let Some(i) = impact { self.starbases.damage.waiting.entry(id).or_default().push_front(i); }
            return;
        };
        let system = self.system_id();
        self.starbases.damage.busy.insert(id);
        self.defer(async move {
            let result = starbases::hit(&world, hit).await;
            let debris = result.as_ref().ok().and_then(|p| p.debris);
            world.with(system, move |s| {
                if !s.starbases.damage.busy.remove(&id) { return; }
                let view = match result {
                    Err(error) => {
                        tracing::warn!(%error, id, "tower checkpoint deferred");
                        if let Some(i) = impact { s.starbases.damage.waiting.entry(id).or_default().push_front(i); }
                        return;
                    }
                    Ok(view) => view,
                };
                s.starbases.damage.dirty.remove(&id);
                let projected = match view.view {
                    Some(row) => s.apply_starbase(row, false),
                    None => match s.starbases.live.get(&id).cloned() {
                        Some(mut old) => { old.version = hit.version + 1; s.apply_starbase(old, true) }
                        None => Ok(()),
                    },
                };
                if let Err(error) = projected { tracing::warn!(%error, id, "tower checkpoint projection failed"); }
                for child in view.children {
                    if let Err(error) = s.apply_facility(child, false) {
                        tracing::warn!(%error, id, "tower child projection failed");
                    }
                }
                s.resume_impacts(id);
            }).await;
            if let Some(root) = debris {
                if let Err(error) = world.publish_persistent_debris(root).await {
                    tracing::warn!(%error, root, "tower debris projection failed");
                }
            }
        });
    }

    fn submit_facility(&mut self, id: i64, hp: [f64; 3]) {
        let Some(world) = self.world.upgrade() else { return };
        let Some(f) = self.starbases.facilities.get(&id) else { return };
        let version = f.version;
        let system = self.system_id();
        self.starbases.damage.busy.insert(id);
        self.defer(async move {
            let result = if hp[2] <= 0.0 {
                starbases::facilities::disable(&world, id, version).await.map(|_| false)
            } else {
                infinity_storage::dao::starbases::facilities::save_hp(world.db(), id, version, hp)
                    .await.map_err(anyhow::Error::from)
            };
            world.with(system, move |s| {
                if !s.starbases.damage.busy.remove(&id) { return; }
                match result {
                    Ok(saved) => {
                        if saved || s.starbases.facilities.get(&id).is_some_and(|f|
                            f.version > version && f.hp[2] == 0.0 && f.phase != "online") {
                            s.starbases.damage.dirty.remove(&id);
                        }
                    }
                    Err(error) => tracing::warn!(%error, id, "facility checkpoint deferred"),
                }
                s.resume_impacts(id);
            }).await;
        });
    }
}
