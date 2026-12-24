//! Force-field projection, contact and session admission. playerOwned.py compares
//! public harmonics for presentation only; the scene never treats one as a grant.
use super::*;
use crate::space::{add, dot, norm, scale, sub, system::observers::{BallToken, ObserverToken}};
use infinity_core::consts::CATEGORY_SHIP;
use std::collections::HashSet;

/// SDE Force Field, group 411.
pub(super) const FIELD: i32 = 16103;
/// Server contact policy, metres and metres per second respectively.
const CLEARANCE: f64 = 1.0;
const OUTWARD: f64 = 10.0;

#[cfg(all(test, feature = "tests-space"))]
mod tests;

#[derive(Default)]
pub(super) struct Fields {
    radii: HashMap<i64, f64>,
    admissions: HashMap<i64, Grant>,
    protected: HashSet<i64>,
    landed: HashSet<i64>,
    scratch: Vec<i64>,
}

struct Grant {
    pilot: i64,
    ship: BallToken,
    observer: ObserverToken,
    matches: Vec<(i64, i64)>,
}

fn member(ship: &Ball, row: &Snapshot) -> bool {
    (row.allow_corp && ship.corp_id > 0 && ship.corp_id == row.corp_id)
        || (row.allow_alliance && ship.alliance_id > 0 && Some(ship.alliance_id) == row.alliance_id)
}

// Earliest contact with a sphere expanded by the hull. Use the closest point
// on the line to avoid subtracting nearly equal squared astronomical distances.
fn contact(start: V3, end: V3, center: V3, radius: f64) -> Option<(f64, V3)> {
    let offset = sub(start, center);
    let travel = sub(end, start);
    let r2 = radius * radius;
    let (time, outward) = if dot(offset, offset) <= r2 {
        (0.0, offset)
    } else {
        let len2 = dot(travel, travel);
        let toward = -dot(offset, travel);
        if toward <= 0.0 || len2 == 0.0 { return None; }
        let closest = toward / len2;
        let delta = add(offset, scale(travel, closest));
        let chord = r2 - dot(delta, delta);
        if chord < 0.0 { return None; }
        let t = closest - (chord / len2).sqrt();
        if t > 1.0 { return None; }
        (t, add(offset, scale(travel, t)))
    };
    Some((time, if outward == [0.0; 3] { [1.0, 0.0, 0.0] } else { norm(outward) }))
}

impl System {
    pub(super) fn remove_sphere(&mut self, tower: i64) -> Result<()> {
        if let Some(field) = self.starbases.live.get(&tower).and_then(|r| r.field_id) {
            self.remove_ball(field).context("force field removal blocked")?;
            self.starbases.fields.radii.remove(&tower);
            self.starbases.fields.admissions.retain(|_, grant| {
                grant.matches.retain(|&(id, _)| id != tower);
                !grant.matches.is_empty()
            });
        }
        Ok(())
    }

    pub(super) fn sync_sphere(&mut self, row: &Snapshot, radius: f64) -> Result<bool> {
        let tower = row.item_id;
        let previous = self.starbases.live.get(&tower);
        let old_id = previous.and_then(|r| r.field_id);
        if row.field_id.is_none() && old_id.is_none() { return Ok(false); }
        if let Some(id) = row.field_id {
            ensure!(id > 0 && id != tower && (old_id == Some(id) || !self.contains(id))
                && matches!(row.pos_state, 3 | 4) && row.field_started_ms.is_some()
                && !matches!(row.harmonic, 0 | UNSET) && radius.is_finite() && radius > 0.0,
                "invalid force field projection");
            ensure!(self.starbases.fields.radii.iter().all(|(&other, &r)| other == tower
                || dist(row.position, self.starbases.live[&other].position) >= radius + r),
                "overlapping force fields");
        }
        let invalidate = previous.is_none_or(|old| old.field_id != row.field_id
            || old.password_generation != row.password_generation);
        if !invalidate && previous.is_some_and(|old| old.position == row.position && old.corp_id == row.corp_id
            && old.alliance_id == row.alliance_id && old.allow_corp == row.allow_corp
            && old.allow_alliance == row.allow_alliance && old.harmonic == row.harmonic
            && old.field_started_ms == row.field_started_ms) { return Ok(false); }
        if invalidate { self.remove_sphere(tower)?; }
        else if let Some(id) = old_id { self.remove_ball(id).context("force field update blocked")?; }
        if let Some(id) = row.field_id {
            let mut sphere = tower_ball(row, radius as f32, 1.0);
            sphere.id = id;
            sphere.type_id = FIELD;
            sphere.massive = false;
            sphere.free = false;
            sphere.health = [1.0; 3];
            sphere.corp_id = if row.allow_corp { row.corp_id } else { UNSET };
            sphere.alliance_id = row.alliance_id.filter(|_| row.allow_alliance).unwrap_or(UNSET);
            sphere.slim = vec![
                ("corpID", Value::Int(row.corp_id)),
                ("allianceID", row.alliance_id.map_or(Value::None, Value::Int)),
                ("controlTowerID", Value::Int(tower)),
                ("harmonic", Value::Int(row.harmonic)),
                ("forcefieldStartTime", Value::Int(filetime_from_unix_ms(row.field_started_ms.unwrap()))),
            ];
            self.insert(sphere);
            ensure!(self.contains(id), "force field insertion blocked");
            self.starbases.fields.radii.insert(tower, radius);
        }
        Ok(true)
    }

    pub fn inside_force_field(&self, pos: V3) -> Option<i64> {
        self.starbases.fields.radii.iter().find_map(|(&tower, &radius)|
            (dist(pos, self.starbases.live.get(&tower)?.position) < radius).then_some(tower))
    }

    pub fn inside_force_field_ball(&self, ball_id: i64) -> Option<i64> {
        self.inside_force_field(self.ball(ball_id)?.pos)
    }

    fn field_ship(&self, b: &Ball) -> bool {
        b.free && (b.char_id.is_some() || self.sde().and_then(|s| s.types.get(b.type_id))
            .is_some_and(|ty| ty.category_id == Some(CATEGORY_SHIP)))
    }

    pub(crate) fn force_field_member(&self, ship: i64, tower: i64) -> bool {
        self.ball(ship).is_some_and(|b| self.field_ship(b) && self.starbases.live.get(&tower)
            .is_some_and(|r| r.field_id.is_some() && member(b, r)))
    }

    pub fn force_field_allows(&self, ship_id: i64, tower_id: i64) -> bool {
        let Some(row) = self.starbases.live.get(&tower_id).filter(|r| r.field_id.is_some()) else { return false };
        let ship_id = if self.installed_squadron(ship_id).is_some() {
            let Some(parent) = self.fighter_field_parent(ship_id) else { return false };
            parent
        } else { ship_id };
        if self.force_field_member(ship_id, tower_id) { return true; }
        self.starbases.fields.admissions.get(&ship_id).is_some_and(|g| {
            g.matches.contains(&(tower_id, row.password_generation)) && self.ball_token_current(g.ship)
                && self.pilot_observer(g.pilot) == Some((ship_id, g.observer))
        })
    }

    pub(crate) fn force_field_protected(&self, id: i64) -> bool {
        let Some(b) = self.ball(id) else { return false };
        if b.type_id == FIELD { return true; }
        if self.starbases.live.contains_key(&id) { return false; }
        self.inside_force_field(b.pos).is_some_and(|tower| self.starbases.facilities.contains_key(&id)
            || self.force_field_allows(id, tower))
    }

    pub(crate) fn force_field_blocks(&self, source: i64, target: i64) -> bool {
        self.force_field_protected(source) || self.force_field_protected(target)
    }

    pub(crate) fn field_candidates(&mut self, pilot: i64, ship: i64)
        -> Option<(BallToken, ObserverToken, Vec<(i64, i64, i64)>)> {
        let (ego, observer) = self.pilot_observer(pilot)?;
        if ship != ego || self.inside_force_field_ball(ship).is_some() { return None; }
        let token = self.capture_ball(ship)?;
        let visible = self.starbases.live.values().filter_map(|r| {
            let field = r.field_id?;
            self.visible_to(pilot, field).then_some((r.item_id, field, r.password_generation))
        }).collect();
        Some((token, observer, visible))
    }

    pub(crate) fn apply_field_password(&mut self, pilot: i64, id: i64, ship: BallToken,
        observer: ObserverToken, verified: Vec<(i64, i64, i64)>) -> bool {
        if self.pilot_observer(pilot) != Some((id, observer)) || !self.ball_token_current(ship)
            || self.inside_force_field_ball(id).is_some() { return false; }
        let matches: Vec<_> = verified.into_iter().filter_map(|(tower, field, generation)| {
            let r = self.starbases.live.get(&tower)?;
            (r.field_id == Some(field) && r.password_generation == generation && self.visible_to(pilot, field))
                .then_some((tower, generation))
        }).collect();
        self.forget_force_field(id);
        if !matches.is_empty() {
            self.starbases.fields.admissions.insert(id, Grant { pilot, ship, observer, matches });
        }
        self.refresh_force_field(id);
        true
    }

    pub(crate) fn forget_force_field(&mut self, id: i64) {
        self.starbases.fields.admissions.remove(&id);
        self.starbases.fields.protected.remove(&id);
    }

    pub(crate) fn field_warp_exit(&mut self, id: i64) {
        if !self.starbases.fields.radii.is_empty() { self.starbases.fields.landed.insert(id); }
    }

    pub(crate) fn force_field_step(&mut self) {
        if !self.starbases.fields.radii.is_empty() { self.visit_field_ships(true); }
        self.starbases.fields.landed.clear();
        self.repair_starbases();
    }

    pub(super) fn refresh_fields(&mut self) {
        self.visit_field_ships(false);
    }

    fn visit_field_ships(&mut self, sweep: bool) {
        let mut ids = std::mem::take(&mut self.starbases.fields.scratch);
        ids.extend(self.balls().filter(|b| self.field_ship(b) || self.installed_squadron(b.id).is_some() || (!sweep
            && self.starbases.facilities.contains_key(&b.id))).map(|b| b.id));
        for id in ids.drain(..) {
            self.correct_field(id, sweep && !self.starbases.fields.landed.contains(&id));
        }
        self.starbases.fields.scratch = ids;
    }

    pub(crate) fn refresh_force_field(&mut self, id: i64) {
        if !self.starbases.fields.radii.is_empty()
            && (self.starbases.facilities.contains_key(&id) || self.installed_squadron(id).is_some()
                || self.ball(id).is_some_and(|b| self.field_ship(b))) {
            self.correct_field(id, false);
            if self.ball(id).is_some_and(|b| self.field_ship(b)) {
                let mut ids = std::mem::take(&mut self.starbases.fields.scratch);
                ids.extend(self.controlled_craft.iter().filter_map(|(&child, control)|
                    (control.controller == Some(id) && self.installed_squadron(child).is_some()).then_some(child)));
                for child in ids.drain(..) { self.correct_field(child, false); }
                self.starbases.fields.scratch = ids;
            }
        }
    }

    fn correct_field(&mut self, id: i64, sweep: bool) {
        let Some(b) = self.ball(id) else { return };
        let fighter = self.installed_squadron(id).is_some();
        if fighter || self.field_ship(b) {
            let start = if sweep { b.old_pos } else { b.pos };
            let hit = self.starbases.fields.radii.iter().filter_map(|(&tower, &radius)| {
                if b.is_warping() || self.force_field_allows(id, tower) { return None; }
                let center = self.starbases.live[&tower].position;
                let edge = radius + f64::from(b.radius);
                let (time, axis) = contact(start, b.pos, center, edge)?;
                Some((time, tower, center, edge, axis))
            }).min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
            if let Some((_, _, center, edge, axis)) = hit {
                let pos = add(center, scale(axis, edge + CLEARANCE));
                let vel = add(b.vel, scale(axis, (OUTWARD - dot(b.vel, axis)).max(0.0)));
                let ball = self.balls.get_mut(&id).unwrap();
                ball.pos = pos;
                ball.old_pos = pos;
                ball.vel = vel;
                ball.old_vel = vel;
                ball.segment_acceleration = None;
                self.refresh_scene_location(id);
                self.publish_destiny(id, |stamp| [("SetBallPosition", pos), ("SetBallVelocity", vel)]
                    .into_iter().map(|(name, v)| event(stamp, name, vec![Value::Int(id),
                        Value::Float(v[0]), Value::Float(v[1]), Value::Float(v[2])])).collect());
            }
            let ball = &self.balls[&id];
            let code = self.starbases.fields.radii.iter().filter_map(|(&tower, &radius)| {
                if !self.force_field_allows(id, tower) { return None; }
                let d = dist(ball.pos, self.starbases.live[&tower].position);
                Some((d >= radius, d, tower))
            }).min_by(|a,b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)))
                .map_or(UNSET, |(_, _, tower)| self.starbases.live[&tower].harmonic);
            if ball.harmonic() != code {
                let slim = &mut self.balls.get_mut(&id).unwrap().slim;
                slim.retain(|(key, _)| *key != "harmonic");
                if code != UNSET { slim.push(("harmonic", Value::Int(code))); }
                self.field_harmonic_changed(id);
            }
        }
        if fighter { self.stop_field_fighter_orders(id); }
        if self.force_field_protected(id) {
            if self.starbases.fields.protected.insert(id) { self.field_entry(id); }
        } else { self.starbases.fields.protected.remove(&id); }
    }
}
