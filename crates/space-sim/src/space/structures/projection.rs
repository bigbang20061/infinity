//! Full slim replacements for structureBracket.py and spaceObject/structure.py.
//! Only a committed unanchor replaces the structure with a scoopable root.

use super::{Ball, Resident, Structure, System, state::Package};
use crate::space::{MODE_STOP, WarpState, event};
use anyhow::{Context, Result, ensure};
use marshal::Value;

/// structures/const.py STATE_UNANCHORED.
const UNANCHORED: i64 = 1;
/// Destiny affiliation sentinel for an unaffiliated corporation.
const NO_ALLIANCE: i64 = -1;

fn root(item: Package, radius: f64, mass: f64) -> Ball {
    let pos = [item.x, item.y, item.z];
    Ball {
        id: item.item_id, type_id: item.type_id, owner_id: item.owner_id,
        corp_id: item.owner_id, alliance_id: NO_ALLIANCE, char_id: None,
        mode: MODE_STOP, radius: radius as f32, mass, signature_radius: None,
        max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos, old_pos: pos,
        vel: [0.0; 3], old_vel: [0.0; 3], segment_acceleration: None,
        goto: [0.0; 3], follow_id: 0, follow_range: 0.0, free: true,
        global: false, massive: false, interactive: false, warp: WarpState::default(),
        last_ms: 0, interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0,
        cloak_until: 0, health: [1.0; 3], launcher: 0,
        slim: Vec::new(),
    }
}

pub(super) fn package(item: Package, radius: f64, mass: f64) -> Ball {
    let mut next = root(item, radius, mass);
    next.slim = vec![
            ("corpID", Value::Int(item.owner_id)), ("allianceID", Value::None),
            ("state", Value::Int(UNANCHORED)), ("timer", Value::None),
            ("unanchoring", Value::None), ("docked", Value::Int(0)),
            ("deedState", Value::Bool(false)), ("repairing", Value::None),
            ("deployTimes", Value::None), ("modules", Value::list([])),
            ("damage", Value::tuple([1.0; 3].map(Value::Float))),
    ];
    next
}

pub(super) fn ball(row: &Structure, packaged: bool, radius: f64, mass: f64) -> Result<Ball> {
    let item = Package {
        item_id: row.structure_id, type_id: i32::try_from(row.type_id)?, owner_id: row.owner_corp_id,
        x: row.x, y: row.y, z: row.z,
    };
    if packaged { return Ok(package(item, radius, mass)); }
    let mut next = root(item, radius, mass);
    next.free = false;
    next.massive = true;
    next.alliance_id = row.alliance_id.unwrap_or(NO_ALLIANCE);
    if row.core_item_id.is_none() { next.health = [0.0, 0.0, 1.0]; }
    let timer = row.timer_start.zip(row.timer_end).map_or(Value::None, |(start, end)| {
        Value::tuple([Value::Int(start), Value::Int(end), Value::None])
    });
    next.slim = vec![
        ("corpID", Value::Int(row.owner_corp_id)),
        ("allianceID", row.alliance_id.map_or(Value::None, Value::Int)),
        ("name", Value::unicode(row.name.clone())), ("state", Value::Int(row.state)),
        ("timer", timer), ("upkeepState", Value::Int(row.upkeep_state)),
        ("unanchoring", row.unanchor_at.map_or(Value::None, Value::Int)),
        ("docked", Value::Int(0)), ("deedState", Value::Bool(row.core_item_id.is_some())),
        ("repairing", Value::None), ("deployTimes", Value::None), ("modules", Value::list([])),
        ("damage", Value::tuple(next.health.map(Value::Float))),
        ("dunRotation", Value::tuple([row.yaw.to_degrees(), 0.0, 0.0].map(Value::Float))),
    ];
    Ok(next)
}

impl System {
    pub(in crate::space) fn structures_pending(&self) -> bool {
        self.structures.writer.strong_count() != 0 || self.structures.resident.keys()
            .any(|&id| !self.ball(id).is_some_and(|b| self.structure_clean(b)))
    }

    pub(in crate::space) fn structure_clean(&self, ball: &Ball) -> bool {
        self.structures.resident.get(&ball.id).is_some_and(|entry| {
            let old = &entry.expected;
            self.ball_token_current(entry.token) && ball.type_id == old.type_id
                && ball.owner_id == old.owner_id && ball.corp_id == old.corp_id
                && ball.alliance_id == old.alliance_id && ball.char_id.is_none()
                && ball.pos == old.pos && ball.radius == old.radius && ball.mass == old.mass
                && ball.mode == MODE_STOP && ball.vel == [0.0; 3] && ball.cloak == 0
                && ball.free == old.free && ball.massive == old.massive && !ball.interactive
                && !ball.global && ball.health == old.health && ball.slim == old.slim
        })
    }

    pub(super) fn install_structure(&mut self, next: Ball, version: Option<(i64, i64)>, packaged: bool) -> Result<()> {
        let id = next.id;
        if self.structures.removed.get(&id).is_some_and(|&when| version.is_none_or(|v| v.0 <= when)) {
            return Ok(());
        }
        let old = self.structures.resident.get(&id);
        if old.is_some_and(|r| r.packaged || r.version > version || (r.version == version && !packaged)) {
            return Ok(());
        }
        let changing = old.is_some();
        if changing {
            ensure!(self.ball(id).is_some_and(|b| self.structure_clean(b)), "structure projection changed");
        } else {
            ensure!(!self.contains(id), "structure identity conflict");
        }
        if changing && !packaged {
            let resident = self.ball(id).context("missing structure")?;
            if resident.owner_id != next.owner_id || resident.alliance_id != next.alliance_id {
                self.remove_ball(id).context("structure transfer blocked")?;
                self.insert(next.clone());
            } else {
                self.replace_slim(id, next.slim.clone());
                if self.ball(id).is_some_and(|b| b.health != next.health) { self.set_health(id, next.health); }
            }
            let slim = next.slim_item();
            self.publish_destiny(id, |stamp| vec![event(stamp, "OnSlimItemChange", vec![Value::Int(id), slim])]);
        } else {
            if changing { self.remove_ball(id).context("structure removal blocked")?; }
            self.insert(next.clone());
        }
        let token = self.capture_ball(id).context("structure insertion blocked")?;
        self.structures.resident.insert(id, Resident { token, expected: next, version, packaged });
        self.structures.removed.remove(&id);
        Ok(())
    }

    pub(super) fn remove_package(&mut self, id: i64) -> Result<()> {
        let entry = self.structures.resident.get(&id).context("missing package")?;
        ensure!(entry.packaged && self.ball(id).is_some_and(|b| self.structure_clean(b)), "not a package");
        let cutoff = entry.version.map_or_else(infinity_core::time::filetime_now, |v| v.0);
        self.remove_ball(id).context("package removal blocked")?;
        self.structures.resident.remove(&id);
        self.structures.removed.insert(id, cutoff);
        Ok(())
    }
}
