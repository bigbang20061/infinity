//! Committed POS facilities. The actor owns the repair cycle and health;
//! service jobs own the phase and parent. No repair timers survive unload.
use super::*;
use crate::services::{combat::ATTR_HP, starbases::facilities::released};

/// Structure repair array, SDE group 840.
const REPAIR_ARRAY: i32 = 27676;
/// Server repair policy: one target per minute, centre distance in metres.
const REPAIR_INTERVAL: i64 = 60;
const REPAIR_RANGE: f64 = 10_000.0;
const REPAIR_POINTS: f64 = 1_000.0;

impl World {
    pub(crate) async fn project_facility(&self, row: Facility, removed: bool) -> Result<()> {
        let _guard = self.starbase_gates.enter(row.system_id).await;
        self.with(row.system_id, move |s| s.apply_facility(row, removed)).await.unwrap_or(Ok(()))
    }
}

impl System {
    pub(super) fn apply_facility(&mut self, mut row: Facility, removed: bool) -> Result<()> {
        let id = row.item_id;
        ensure!(row.system_id == self.system_id(), "wrong facility system");
        let previous = self.starbases.facilities.get(&id);
        if self.starbases.removed.get(&id).is_some_and(|&v| v >= row.version)
            || previous.is_some_and(|old| old.version > row.version || (!removed && old.version == row.version)) {
            return Ok(());
        }
        ensure!(!self.contains(id) || previous.is_some(), "facility identity conflict");
        self.release_controller(id);
        if removed {
            if self.contains(id) { self.remove_ball(id).context("facility removal blocked")?; }
            self.starbases.facilities.remove(&id);
            self.starbases.removed.insert(id, row.version);
            self.starbases.repairs.remove(&id);
            self.starbases.damage.remove(id);
            self.forget_force_field(id);
            return Ok(());
        }
        let sde = self.sde().context("facility scene missing SDE")?;
        ensure!(released(sde, row.type_id), "unknown POS facility");
        let ty = sde.types.get(row.type_id).context("missing facility type")?;
        let radius = ty.radius.context("missing facility radius")?;
        let mass = ty.fit_attribute(ATTR_MASS).filter(|&v| v > 0.0).unwrap_or(1.0);
        let state = match row.phase.as_str() {
            "free" | "unanchoring" => 0, "anchored" | "anchoring" => 1,
            "onlining" => 2, "online" => 4, _ => anyhow::bail!("invalid facility state"),
        };
        if row.hp[2] > 0.0 { if let Some(hp) = self.starbases.damage.pending_hp(id) { row.hp = hp; } }
        let mut next = tower_ball(&Snapshot {
            item_id: id, type_id: row.type_id, system_id: row.system_id, position: row.position,
            corp_id: row.corp_id, alliance_id: row.alliance_id, pos_state: state,
            pos_timestamp: row.started_ms.map(filetime_from_unix_ms), free: row.phase == "free",
            version: row.version, harmonic: UNSET, allow_corp: false, allow_alliance: false,
            field_id: None, field_started_ms: None, password_generation: 0, hp: row.hp,
            alert_ms: None, pos_delay_ms: 0,
        }, radius as f32, mass);
        for (key, value) in &mut next.slim {
            match *key {
                "controlTowerID" => *value = row.tower_id.map_or(Value::None, Value::Int),
                "incapacitated" => *value = Value::Bool(row.hp[2] <= 0.0),
                _ => {}
            }
        }
        if self.ball(id).is_some_and(|b| b.pos == next.pos && b.free == next.free
            && b.owner_id == next.owner_id && b.alliance_id == next.alliance_id) {
            self.replace_slim(id, next.slim);
            let ball = self.ball(id).context("missing facility")?;
            let slim = ball.slim_item();
            if ball.health != row.hp { self.set_health(id, row.hp); }
            self.publish_destiny(id, |stamp| vec![event(stamp, "OnSlimItemChange", vec![Value::Int(id), slim])]);
        } else {
            if self.contains(id) { self.remove_ball(id).context("facility refresh blocked")?; }
            self.insert(next);
            ensure!(self.contains(id), "facility insertion blocked");
        }
        if row.type_id == REPAIR_ARRAY && state == 4 && row.hp[2] > 0.0 {
            let due = self.current_time() + REPAIR_INTERVAL;
            self.starbases.repairs.entry(id).or_insert(due);
        } else { self.starbases.repairs.remove(&id); }
        self.starbases.removed.remove(&id);
        self.starbases.facilities.insert(id, row);
        self.refresh_force_field(id);
        Ok(())
    }

    pub(super) fn facility_online(&self, f: &Facility, tower: i64) -> bool {
        f.phase == "online" && f.tower_id == Some(tower) && f.hp[2] > 0.0
            && self.starbases.live.get(&tower).is_some_and(|r| matches!(r.pos_state, 3 | 4)
                && r.corp_id == f.corp_id && r.hp[2] > 0.0)
    }

    pub(crate) fn facility_access(&self, ship: i64, id: i64, tower: i64) -> bool {
        self.starbases.facilities.get(&id).is_some_and(|f| self.facility_online(f, tower))
            && self.force_field_allows(ship, tower)
    }

    pub(super) fn repair_starbases(&mut self) {
        self.step_controllers();
        let now = self.current_time();
        let mut due = Vec::new();
        for (&id, next) in &mut self.starbases.repairs {
            if *next <= now { *next = now + REPAIR_INTERVAL; due.push(id); }
        }
        due.sort_unstable();
        for source in due {
            let Some(array) = self.starbases.facilities.get(&source) else { continue };
            let Some(tower) = array.tower_id.filter(|&t| self.facility_online(array, t)) else { continue };
            let target = self.starbases.facilities.values().filter_map(|f|
                (f.tower_id == Some(tower)).then_some(f.item_id)).chain([tower]).filter(|id| {
                    self.ball(*id).is_some_and(|b| b.health[2] > 0.0 && (b.health[0] < 1.0 || b.health[1] < 1.0)
                        && dist(b.pos, array.position) <= REPAIR_RANGE)
                        && !self.starbases.damage.busy(*id)
                        && !self.starbases.live.get(id).is_some_and(|r| r.pos_state == 3)
                }).min();
            let Some(id) = target else { continue };
            let b = &self.balls[&id];
            let Some(ty) = self.sde().and_then(|s| s.types.get(b.type_id)) else { continue };
            let mut hp = b.health;
            for layer in 0..2 {
                if let Some(max) = ty.fit_attribute(ATTR_HP[layer]).filter(|v| *v > 0.0) {
                    hp[layer] = (hp[layer] + REPAIR_POINTS / max).min(1.0);
                }
            }
            if hp != b.health { self.dirty_starbase(id, hp); }
        }
    }
}
