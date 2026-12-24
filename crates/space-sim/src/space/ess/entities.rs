//! Cold ESS scenery from durable identities, retained policy and SDE geometry.
//! Mirrors ESS/beacon/acceleration-gate slim-item consumers. These rigid scene
//! objects have no inventory or combat record and never materialize SQL rows.
use anyhow::{ensure, Context};
use infinity_sde::Sde;
use infinity_storage::dao::ess::systems::Row;
use infinity_service::call::{db_err, CallError};
use crate::{lua::content::ess::Policy, space::{Ball, System, WarpState, MODE_RIGID, CELESTIAL_STATIC_MASS}};
use marshal::Value;

/// Place both chambers above every loaded celestial (including stargates) and
/// NPC station. A Y-axis clearance keeps the X-offset inner chamber equally
/// isolated without adding any topology or visibility mechanism.
pub(crate) fn scene_origin(sde: &Sde, system: i64, offset: [f64; 3], inner_offset: f64) -> Result<[f64; 3], CallError> {
    let calculate = || -> anyhow::Result<[f64; 3]> {
        let clearance = super::super::system::interest::BUBBLE_EDGE * 4.0;
        let positions = sde.map.celestials(system).map(|body| (body.x, body.y, body.z))
            .chain(sde.map.stations().filter(|station| station.solar_system_id == Some(system))
                .map(|station| (station.x, station.y, station.z)));
        let mut upper: Option<[f64; 3]> = None;
        for (x, y, z) in positions {
            let point = [x.context("missing ESS neighbour X")?, y.context("missing ESS neighbour Y")?, z.context("missing ESS neighbour Z")?];
            ensure!(point.iter().all(|n| n.is_finite()), "invalid ESS neighbour position");
            upper = Some(upper.map_or(point, |old| std::array::from_fn(|axis| old[axis].max(point[axis]))));
        }
        let upper = upper.context("ESS system has no static scene positions")?;
        ensure!(offset.iter().all(|n| n.is_finite()) && inner_offset.is_finite(), "invalid ESS layout offsets");
        let mut outer = crate::space::add(upper, offset);
        outer[1] = upper[1] + offset[1].max(clearance);
        ensure!(outer.iter().all(|n| n.is_finite()) && (outer[0] + inner_offset).is_finite(), "ESS scene position overflow");
        Ok(outer)
    };
    calculate().map_err(db_err)
}

pub(crate) struct Prepared {
    row: Row,
    balls: Vec<Ball>,
    gate: (i64, [f64; 3], f64),
    field_radius: f64,
    link_range: f64,
    dbuffs: Vec<(i32, f64)>,
}

impl Prepared {
    pub(crate) fn new(sde: &Sde, row: Row, policy: &Policy, outer: [f64; 3]) -> Result<Self, CallError> {
        Self::build(sde, row, policy, outer).map_err(db_err)
    }
    fn build(sde: &Sde, row: Row, policy: &Policy, outer: [f64; 3]) -> anyhow::Result<Self> {
        ensure!(outer.iter().all(|n| n.is_finite()), "invalid ESS scene position");
        let beacon_id = row.beacon_item_id.context("ESS beacon identity is not allocated")?;
        let gate_id = row.gate_item_id.context("ESS gate identity is not allocated")?;
        let ess_type = i32::try_from(policy.ess_type_id)?;
        let definition = sde.space_components.ess(ess_type).context("missing ESS components")?;
        let gate_type = i32::try_from(policy.gate_type_id)?;
        let gate_range = sde.types.get(gate_type).and_then(|ty| ty.attribute(i32::try_from(policy.gate_activation_attribute).ok()?))
            .context("missing ESS gate activation range")?;
        let inner = crate::space::add(outer, [policy.inner_offset_m, 0.0, 0.0]);
        let gate_position = crate::space::add(outer, [policy.gate_offset_m, 0.0, 0.0]);
        let mut balls = Vec::with_capacity(3);
        for (id, type_id, position, global) in [
            (beacon_id, i32::try_from(policy.beacon_type_id)?, outer, true),
            (gate_id, gate_type, gate_position, false),
            (row.ess_item_id, ess_type, inner, false),
        ] {
            let radius = sde.types.get(type_id).and_then(|ty| ty.radius).context("missing ESS scenery radius")? as f32;
            ensure!(radius.is_finite() && radius > 0.0, "invalid ESS scenery radius");
            balls.push(Ball { id, type_id, owner_id: policy.owner_id, corp_id: policy.owner_id, alliance_id: -1,
                char_id: None, signature_radius: None, mode: MODE_RIGID, radius, mass: CELESTIAL_STATIC_MASS,
                max_vel: 0.0, agility: 1.0, speed_fraction: 0.0, pos: position, vel: [0.0; 3], old_pos: position,
                old_vel: [0.0; 3], segment_acceleration: None, goto: [0.0; 3], follow_id: 0, follow_range: 0.0,
                free: false, global, massive: true, interactive: false, warp: WarpState::default(), last_ms: 0,
                interpolation_anchor_ms: 0, effect_stamp: 0, cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0,
                slim: vec![("essID", Value::Int(row.ess_item_id))],
            });
        }
        let radius = f64::from(balls.last().context("missing ESS ball")?.radius);
        let landing = crate::space::add(inner, [radius + policy.arrival_surface_distance_m, 0.0, 0.0]);
        Ok(Self { gate: (gate_id, landing, gate_range), row, balls,
            field_radius: definition.field_radius_m, link_range: definition.link_range_m, dbuffs: definition.dbuffs.clone() })
    }
    pub(crate) fn install(self, actor: &mut System) {
        actor.ess.gate = Some(self.gate);
        actor.ess.field_radius = self.field_radius;
        actor.ess.link_range = self.link_range;
        actor.ess.dbuffs = self.dbuffs;
        actor.ess_update(self.row);
        for ball in self.balls { if !actor.contains(ball.id) { actor.insert(ball); } }
    }
}
