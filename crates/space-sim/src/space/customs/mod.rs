//! Physical projections of committed customs offices and gantries. The lifecycle
//! service owns orbital occupancy and deadlines; combat owns resident HP. Client
//! fields follow planetInfoSvc.py and inSpaceBracket.py (orbital state timers).
mod damage;
pub(crate) use damage::{reset_condition, save_condition};

use super::{Ball, MODE_STOP, System, WarpState, World, dist, event};
use crate::services::{combat::{groups_health::Condition, prepare_condition_with_fit},
    crimewatch::law::{LawCold, ball_affiliation}, customs, fit::Fit, ship::balls::law_inputs};
use anyhow::{Context, Result, ensure};
use infinity_core::consts::dogma::{ATTR_MASS, ATTR_SIGNATURE_RADIUS};
use infinity_storage::dao::customs::{FREE, GANTRY, INTERBUS, Office, POCO, REINFORCED};
use marshal::Value;
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub(super) struct Scene {
    rows: HashMap<i64, Office>,
    removed: HashMap<i64, (i64, i64)>,
    // Close the damage window before the deferred reinforcement commits.
    entering: HashSet<i64>,
    // Dropping the transaction's only strong reference also releases failed attempts.
    replacing: Option<(i64, std::sync::Weak<()>)>,
}

fn version(row: &Office) -> (i64, i64) { (row.updated_at, row.generation) }

/// Called under the same per-system publication gate as cold starbases. An
/// overlapping job either appears in this read or reaches the registered actor.
pub(super) async fn restore(world: &World, system: &mut System, cold: &LawCold) -> Result<()> {
    let rows = customs::cold(world, system.system_id()).await
        .map_err(|e| anyhow::anyhow!("cold customs offices: {e:?}"))?;
    for row in rows {
        ensure!(!system.contains(row.item_id), "duplicate cold customs body");
        let body = prepare(world, &row, cold).await?;
        system.install_customs(row, body)?;
    }
    Ok(())
}

impl World {
    pub(crate) async fn orbital_gate(&self, system:i64) -> tokio::sync::OwnedMutexGuard<()> {
        self.starbase_gates.enter(system).await
    }

    /// Post-commit only. Never load a system for a deadline or removal.
    pub(crate) async fn project_customs(&self, row: Office, removed: bool) -> Result<()> {
        let system = row.system_id;
        let cold = LawCold::acquire(self).await;
        let _gate = self.starbase_gates.enter(system).await;
        if removed {
            return self.with(system, move |s| s.remove_customs(row)).await.unwrap_or(Ok(()));
        }
        let id = row.item_id;
        let kind = row.type_id;
        let Some(birth) = self.with(system, move |s| {
            s.customs.rows.get(&id).is_none_or(|old| old.type_id != kind)
        }).await else { return Ok(()); };
        if birth {
            let body = prepare(self, &row, &cold).await?;
            self.with(system, move |s| s.install_customs(row, body)).await.unwrap_or(Ok(()))
        } else {
            self.with(system, move |s| s.update_customs(row)).await.unwrap_or(Ok(()))
        }
    }
}

struct Body {
    ball: Ball,
    condition: Condition,
    fit: Fit,
    law: super::combat::law::LawInputs,
}

async fn prepare(world: &World, row: &Office, cold: &LawCold) -> Result<Body> {
    let sde = world.sde();
    let kind = row.type_id;
    ensure!(matches!(kind, GANTRY | POCO | INTERBUS), "unsupported customs type");
    let ty = sde.types.get(kind).context("missing customs type")?;
    let radius = ty.radius.filter(|v| v.is_finite() && *v > 0.0).context("missing customs radius")?;
    let mass = ty.fit_attribute(ATTR_MASS).filter(|v| v.is_finite() && *v > 0.0).context("missing customs mass")?;
    let law = law_inputs(world, row.owner_id, kind, cold).await
        .map_err(|e| anyhow::anyhow!("customs law: {e:?}"))?;
    let (_, alliance) = ball_affiliation(&law.owner);
    let fit = Fit::for_space_type(sde.clone(), kind, Vec::new());
    let mut condition = prepare_condition_with_fit(world.db(), row.item_id, &fit.dogma).await
        .map_err(|e| anyhow::anyhow!("customs condition: {e:?}"))?.into_condition();
    if row.state == REINFORCED { condition.now[0] = condition.stats.max[0] * damage::THRESHOLD; }
    ensure!(condition.stats.max.iter().all(|v| *v > 0.0), "missing customs HP");
    let health = std::array::from_fn(|i| condition.now[i] / condition.stats.max[i]);
    let pos = [row.x, row.y, row.z];
    let now = infinity_core::time::now_ms();
    let ball = Ball {
        id: row.item_id, type_id: kind, owner_id: row.owner_id, corp_id: row.owner_id,
        alliance_id: alliance, char_id: None, mode: MODE_STOP, radius: radius as f32, mass,
        signature_radius: Some(fit.dogma.value(infinity_dogma::Key::Ship, ATTR_SIGNATURE_RADIUS)),
        max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos, old_pos: pos, vel: [0.0; 3],
        old_vel: [0.0; 3], segment_acceleration: None, goto: [0.0; 3], follow_id: 0,
        follow_range: 0.0, free: row.state == FREE, global: true, massive: true, interactive: false,
        warp: WarpState::default(), last_ms: now, interpolation_anchor_ms: now, effect_stamp: 0,
        cloak: 0, cloak_until: 0, health, launcher: 0, slim: slim(row, alliance),
    };
    Ok(Body { ball, condition, fit, law })
}

fn slim(row: &Office, alliance: i64) -> Vec<(&'static str, Value)> {
    vec![
        ("corpID", Value::Int(row.owner_id)),
        ("allianceID", if alliance > 0 { Value::Int(alliance) } else { Value::None }),
        ("planetID", Value::Int(row.planet_id)), ("level", Value::Int(1)),
        ("orbitalState", Value::Int(i64::from(row.state))),
        ("orbitalTimestamp", row.due.map_or(Value::None, Value::Int)),
        ("orbitalHackerID", Value::None), ("orbitalHackerProgress", Value::None),
    ]
}

impl System {
    pub(crate) fn is_customs(&self, id: i64) -> bool { self.customs.rows.contains_key(&id) }

    pub(super) fn customs_clean(&self, ball: &Ball) -> bool {
        self.customs.rows.get(&ball.id).is_some_and(|row| {
            ball.type_id == row.type_id && ball.owner_id == row.owner_id && ball.char_id.is_none()
                && ball.pos == [row.x, row.y, row.z] && ball.free == (row.state == FREE)
                && ball.mode == MODE_STOP && ball.vel == [0.0; 3] && ball.cloak == 0
                && !self.customs.entering.contains(&ball.id)
        })
    }

    pub(crate) fn customs_distance(&self, ship: i64, item: i64) -> Option<f64> {
        let pilot = self.ball(ship).filter(|b| b.char_id.is_some() && !b.is_warping())?;
        let body = self.ball(item).filter(|b| self.customs_clean(b))?;
        Some((dist(self.sample_position(ship)?, body.pos)
            - f64::from(pilot.radius) - f64::from(body.radius)).max(0.0))
    }

    fn obsolete(&self, row: &Office) -> bool {
        self.customs.removed.get(&row.item_id).is_some_and(|v| *v >= version(row))
            || self.customs.rows.get(&row.item_id).is_some_and(|old| version(old) >= version(row))
    }

    fn install_customs(&mut self, row: Office, body: Body) -> Result<()> {
        let id = row.item_id;
        ensure!(self.system_id() == row.system_id, "wrong customs system");
        if self.obsolete(&row) { return Ok(()); }
        if self.contains(id) {
            ensure!(self.customs.rows.get(&id).is_some_and(|old| old.type_id == GANTRY && row.type_id == POCO),
                "customs identity conflict");
            self.remove_ball(id).context("gantry replacement blocked")?;
        }
        self.add_persistent_ship(body.ball);
        self.install_condition(id, body.condition, body.fit);
        let generation = self.combat_membership_generation(id).context("missing orbital combat record")?;
        ensure!(self.bind_cold_law(id, generation, body.law), "missing orbital law");
        self.customs.removed.remove(&id);
        self.customs.rows.insert(id, row);
        Ok(())
    }

    fn update_customs(&mut self, row: Office) -> Result<()> {
        if self.obsolete(&row) { return Ok(()); }
        let id = row.item_id;
        let ball = self.ball(id).context("missing orbital")?;
        let fields = slim(&row, ball.alliance_id);
        if self.customs.rows.get(&id).is_some_and(|old| old.state == REINFORCED && row.state != REINFORCED) {
            let hp = self.actor_combat.get_mut(&id).and_then(|r| r.health.single_mut()).context("missing orbital HP")?;
            hp.shield_at = infinity_core::time::filetime_now();
        }
        if row.state == REINFORCED { self.customs.entering.remove(&id); }
        let free = row.state == FREE;
        let pos = [row.x, row.y, row.z];
        self.command(id, move |ball, stamp, _| {
            let mut changes = Vec::new();
            if ball.pos != pos {
                ball.pos = pos;
                ball.old_pos = pos;
                changes.push(event(stamp, "SetBallPosition", vec![Value::Int(id), Value::Float(pos[0]),
                    Value::Float(pos[1]), Value::Float(pos[2])]));
            }
            if ball.free != free {
                ball.free = free;
                changes.push(event(stamp, "SetBallFree", vec![Value::Int(id), Value::Bool(free)]));
            }
            ball.slim = fields;
            changes.push(event(stamp, "OnSlimItemChange", vec![Value::Int(id), ball.slim_item()]));
            changes
        });
        self.customs.rows.insert(id, row);
        Ok(())
    }

    /// The system publication gate serializes replacements and cold loads.
    /// Refuse even a second, unanchored gantry targeting this planet.
    pub(crate) fn reserve_orbital(&mut self, planet:i64, old:Option<Office>, lease:std::sync::Weak<()>) -> bool {
        if self.customs.rows.values().any(|row|row.planet_id==planet && Some(*row)!=old)
            || self.skyhooks.rows.values().any(|row|row.planet_id==planet) {return false;}
        let Some(row)=old else {return true};
        let id=row.item_id;
        if self.customs.rows.get(&id)!=Some(&row) || self.structure_access_held(id)
            || self.combat_phase(id)!=Some(super::combat::CombatPhase::Live)
            || self.ball(id).is_none_or(|b|!self.customs_clean(b)) {return false;}
        self.customs.replacing=Some((id,lease));
        true
    }

    pub(super) fn retire_orbital(&mut self, row:Office) -> Result<()> {
        self.remove_customs(row)?;
        self.customs.replacing=None;
        Ok(())
    }

    fn remove_customs(&mut self, row: Office) -> Result<()> {
        let id = row.item_id;
        if self.customs.rows.get(&id).is_some_and(|old| version(old) > version(&row)) { return Ok(()); }
        if self.is_customs(id) && self.contains(id) { self.remove_ball(id).context("orbital removal blocked")?; }
        self.forget_customs(id);
        self.customs.removed.entry(id).and_modify(|v| *v = (*v).max(version(&row))).or_insert(version(&row));
        Ok(())
    }

    pub(crate) fn forget_customs(&mut self, id: i64) {
        self.customs.entering.remove(&id);
        if let Some(row) = self.customs.rows.remove(&id) { self.customs.removed.insert(id, version(&row)); }
    }
}

#[cfg(all(test, feature = "tests-space"))]
mod tests;
