//! Control tower scenes from committed game.starbases snapshots and resident SDE types.
//! Mirrors eve/client/script/parklife/playerOwned.py, ui/inflight/moonmining.py
//! and remote/michelle.py. Jobs own deadlines; the actor owns admission,
//! field contacts, online modifiers and unsaved damage between snapshots.

mod field;
mod facilities;
mod damage;
pub(crate) mod control;
use infinity_storage::dao::starbases::facilities::Facility;
use infinity_core::time::filetime_from_unix_ms;

use super::{Ball, MODE_STOP, System, WarpState, World, dist, event};
use crate::services::starbases::{Snapshot, cold};
use anyhow::{Context, Result, ensure};
use infinity_core::{consts::dogma::ATTR_MASS, poison::lock_or_exit, vector::V3};
use marshal::Value;
use std::{collections::HashMap, sync::{Arc, Mutex}};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

#[cfg(all(test, feature = "tests-space"))]
mod tests;

/// moonmining.py uses -1 for disabled access and an unset harmonic.
const UNSET: i64 = -1;

#[derive(Default)]
pub(super) struct Gates(Mutex<HashMap<i64, Arc<AsyncMutex<()>>>>);

impl Gates {
    pub(super) async fn enter(&self, system: i64) -> OwnedMutexGuard<()> {
        let gate = lock_or_exit(self.0.lock()).entry(system).or_default().clone();
        gate.lock_owned().await
    }
}

/// Keep the gate through publication. A job committed during cold installation
/// must either be in the loaded snapshot or reach the new actor afterwards.
pub(super) async fn restore(world: &World, system: &mut System) -> Result<OwnedMutexGuard<()>> {
    let id = system.system_id();
    let guard = world.starbase_gates.enter(id).await;
    for row in cold(world, id).await? {
        ensure!(!system.contains(row.item_id), "duplicate cold tower identity");
        system.apply_starbase(row, false)?;
    }
    for facility in crate::services::starbases::facilities::cold(world, id).await? {
        system.apply_facility(facility, false)?;
    }
    Ok(guard)
}

#[derive(Default)]
pub(super) struct Scene {
    live: HashMap<i64, Snapshot>,
    facilities: HashMap<i64, Facility>,
    repairs: HashMap<i64, i64>,
    control: control::Control,
    fields: field::Fields,
    damage: damage::Damage,
    // Keep the removal revision until unload so a late job cannot undo a scoop.
    removed: HashMap<i64, i64>,
}

impl World {
    pub(crate) async fn project_starbase(&self, row: Snapshot, removed: bool) -> Result<()> {
        let _guard = self.starbase_gates.enter(row.system_id).await;
        self.with(row.system_id, move |s| s.apply_starbase(row, removed)).await.unwrap_or(Ok(()))
    }

    pub(crate) async fn starbase_position(&self, system: i64, ship: i64, char_id: i64,
        tower: Option<i64>, target: Option<(V3, f64)>) -> Result<(V3, f64, Option<V3>)> {
        self.with(system, move |s| {
            let pilot = s.pilot_ball(char_id).filter(|b| b.id == ship && !b.is_warping())
                .context("active pilot ship required")?;
            let position = s.sample_position(ship).context("missing pilot position")?;
            let origin = tower.map(|id| {
                s.ball(id).filter(|b| s.starbase_clean(b) || s.starbases.facilities.contains_key(&id))
                    .map(|b| b.pos).context("missing starbase")
            }).transpose()?;
            if let Some((point, radius)) = target {
                ensure!(point.into_iter().all(f64::is_finite) && radius.is_finite() && radius > 0.0,
                    "invalid tower placement");
                ensure!(!s.balls().any(|b| overlaps(b, tower, point, radius)), "tower placement obstructed");
            }
            Ok((position, f64::from(pilot.radius), origin))
        }).await.context("tower system not running")?
    }
}

fn overlaps(ball: &Ball, tower: Option<i64>, point: V3, radius: f64) -> bool {
    ball.type_id != field::FIELD && !ball.free && Some(ball.id) != tower
        && dist(ball.pos, point) < radius + f64::from(ball.radius)
}

impl Ball {
    pub(super) fn harmonic(&self) -> i64 {
        self.slim.iter().find(|(key, _)| *key == "harmonic")
            .and_then(|(_, value)| value.as_int()).unwrap_or(UNSET)
    }
}

fn tower_ball(row: &Snapshot, radius: f32, mass: f64) -> Ball {
    // Only the separate sphere encodes the switches in its native affiliations.
    Ball {
        id: row.item_id, type_id: row.type_id, owner_id: row.corp_id, char_id: None,
        corp_id: row.corp_id, alliance_id: row.alliance_id.unwrap_or(UNSET),
        mode: MODE_STOP, radius, mass, signature_radius: None, max_vel: 0.0, agility: 1.0,
        speed_fraction: 0.0, pos: row.position, old_pos: row.position, vel: V3::default(),
        old_vel: V3::default(), segment_acceleration: None, goto: V3::default(), follow_id: 0,
        follow_range: 0.0, free: row.free, global: false, massive: true, interactive: false,
        warp: WarpState::default(), last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0,
        cloak: 0, cloak_until: 0, health: row.hp, launcher: 0,
        slim: vec![
            ("corpID", Value::Int(row.corp_id)),
            ("allianceID", row.alliance_id.map_or(Value::None, Value::Int)),
            ("posState", Value::Int(row.pos_state)),
            ("posTimestamp", row.pos_timestamp.map_or(Value::None, Value::Int)),
            ("posDelayTime", if row.pos_delay_ms > 0 { Value::Int(row.pos_delay_ms) } else { Value::None }),
            ("forceFieldID", row.field_id.map_or(Value::None, Value::Int)), ("controllerID", Value::None),
            ("incapacitated", Value::Bool(false)), ("controlTowerID", Value::None),
            ("harmonic", Value::Int(row.field_id.map_or(UNSET, |_| row.harmonic))),
        ],
    }
}

impl System {
    /// Only committed projections enter this table; there are no locally staged writes.
    pub(super) fn starbase_clean(&self, ball: &Ball) -> bool {
        self.starbases.live.get(&ball.id).is_some_and(|row| {
            ball.type_id == row.type_id && ball.owner_id == row.corp_id && ball.char_id.is_none()
                && ball.pos == row.position && ball.free == row.free && ball.mode == MODE_STOP
                && ball.vel == V3::default() && ball.cloak == 0
                && ball.harmonic() == row.field_id.map_or(UNSET, |_| row.harmonic)
        })
    }

    fn apply_starbase(&mut self, row: Snapshot, removed: bool) -> Result<()> {
        let id = row.item_id;
        ensure!(row.system_id == self.system_id(), "wrong tower system");
        if self.starbases.removed.get(&id).is_some_and(|&v| v >= row.version)
            || self.starbases.live.get(&id).is_some_and(|old| old.version > row.version
                || (!removed && old.version == row.version)) {
            return Ok(());
        }
        if let Some(ball) = self.ball(id) {
            ensure!(self.starbase_clean(ball), "tower identity conflict");
        }
        if removed || !matches!(row.pos_state, 3 | 4) || row.hp[2] <= 0.0 {
            self.release_tower(id);
        }
        if removed {
            if self.contains(id) { self.remove_ball(id).context("tower removal blocked")?; }
            self.remove_sphere(id)?;
            self.starbases.live.remove(&id);
            self.starbases.damage.remove(id);
            self.refresh_fields();
            self.starbases.removed.insert(id, row.version);
            return Ok(());
        }
        let sde = self.sde().context("missing scene data")?;
        let tower = sde.starbases.deployable(row.type_id).context("unsupported tower")?;
        let mass = sde.types.get(row.type_id).and_then(|ty| ty.fit_attribute(ATTR_MASS))
            .filter(|m| m.is_finite() && *m > 0.0).context("missing tower mass")?;
        self.install_starbase(row, tower.radius as f32, mass, tower.shield_radius)
    }

    fn install_starbase(&mut self, mut row: Snapshot, radius: f32, mass: f64, shield: f64) -> Result<()> {
        let id = row.item_id;
        let changed = self.sync_sphere(&row, shield)?;
        if let Some(hp) = self.starbases.damage.pending_hp(id) { row.hp = hp; }
        let next = tower_ball(&row, radius, mass);
        let resident = self.ball(id);
        // Rebirth updates interest membership and the native ball record together.
        // State-only changes retain the client's ball and its previous slim item.
        if resident.is_some_and(|b| b.pos == next.pos && b.free == next.free
            && b.harmonic() == next.harmonic() && b.corp_id == next.corp_id
            && b.alliance_id == next.alliance_id && b.owner_id == next.owner_id && b.type_id == next.type_id) {
            self.replace_slim(id, next.slim);
        } else {
            if resident.is_some() { self.remove_ball(id).context("tower refresh blocked")?; }
            self.insert(next);
        }
        let ball = self.ball(id).context("tower insertion blocked")?;
        let health_changed = ball.health != row.hp;
        if self.starbases.live.contains_key(&id) {
            let slim = ball.slim_item();
            self.publish_destiny(id, |stamp| vec![event(stamp, "OnSlimItemChange", vec![Value::Int(id), slim])]);
        }
        self.starbases.removed.remove(&id);
        if health_changed { self.set_health(id, row.hp); }
        self.starbases.live.insert(id, row);
        if changed { self.refresh_fields(); }
        self.check_controllers();
        Ok(())
    }
}
