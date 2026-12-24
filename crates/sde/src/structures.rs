//! Dockable hulls for structures/deployment.py. Category membership alone does not
//! authorize Flex or Metenox. The system index is independent of security and faction.
use crate::{dogma::Dogma, rows::space_components::ComponentRow, types::{TypeData, Types}};
use anyhow::{Context, Result, ensure};
use infinity_core::consts::{CATEGORY_STRUCTURE, dogma::{ATTR_ARMOR_HP, ATTR_SHIELD_CAPACITY, ATTR_STRUCTURE_HP}};
use std::collections::{HashMap, HashSet};

/// Deployment policy: published SDE 3653293 citadels, engineering complexes and refineries.
pub const DEPLOYABLE_TYPES: &[i32] = &[
    35832, 35833, 35834, 40340, 47512, 47513, 47514, 47515, 47516, 75843, 75845, 75849, 75850,
    35825, 35826, 35827, 77464, 77465,
    35835, 35836, 75837, 75846, 75847,
];
/// SDE groups: citadels, engineering complexes and refineries.
const HULL_GROUPS: [i32; 3] = [1657, 1404, 1406];
/// SDE groups: structure quantum cores.
const CORE_GROUP: i32 = 4086;
/// SDE dogmaattributes.structureRequiresDeedType.
const CORE_TYPE: i32 = 3101;
/// SDE dogmaattributes.disallowInHighSec.
const HIGH_SEC: i32 = 1970;
/// SDE 3653293 spacecomponentsbytype.destinyServerBallClass.classID, not a wire mode.
const BALL_CLASS: i32 = 57;
/// SDE 3653293 solarsystemcontent category-65 coverage; reject a partial import.
const BLOCKED_COUNT: usize = 690;

#[derive(Clone, Copy, Debug)]
pub struct Definition {
    pub type_id: i32,
    pub group_id: i32,
    pub core_type_id: i32,
    pub radius: f64,
    pub mass: f64,
    pub shield_hp: f64,
    pub armor_hp: f64,
    pub hull_hp: f64,
    pub disallow_in_high_sec: bool,
}

#[derive(Default)]
pub struct Definitions {
    hulls: HashMap<i32, Definition>,
    blocked: HashSet<i32>,
    beacons: Vec<(i64, [f64; 3])>,
}

impl Definitions {
    pub fn get(&self, type_id: i32) -> Option<&Definition> { self.hulls.get(&type_id) }
    pub fn anchor_blocked(&self, system_id: i32) -> bool { self.blocked.contains(&system_id) }

    pub fn mining_beacon(&self, moon_id: i64) -> Option<[f64; 3]> {
        let index = self.beacons.binary_search_by_key(&moon_id, |row| row.0).ok()?;
        Some(self.beacons[index].1)
    }

    pub fn with_beacons(mut self, mut rows: Vec<(i64, [f64; 3])>) -> Result<Self> {
        ensure!(!rows.is_empty(), "missing moon mining beacons");
        rows.sort_unstable_by_key(|row| row.0);
        let mut previous = 0;
        for (id, position) in &rows {
            ensure!(*id > previous && position.iter().all(|v| v.is_finite()), "invalid or duplicate moon beacon {id}");
            previous = *id;
        }
        self.beacons = rows;
        Ok(self)
    }

    pub fn from_rows(types: &Types, dogma: &Dogma, components: Vec<ComponentRow>, systems: Vec<Option<i32>>) -> Result<Self> {
        let mut blocked = HashSet::with_capacity(systems.len());
        for id in systems {
            let id = id.context("missing blocked system key")?;
            ensure!(id > 0 && blocked.insert(id), "invalid or duplicate blocked system {id}");
        }
        ensure!(blocked.len() == BLOCKED_COUNT, "expected {BLOCKED_COUNT} blocked systems, got {}", blocked.len());
        let mut hulls = HashMap::with_capacity(DEPLOYABLE_TYPES.len());
        for row in components {
            let id = row.key.context("missing structure component key")?.parse::<i32>()?;
            ensure!(DEPLOYABLE_TYPES.contains(&id), "unsupported structure component {id}");
            let data: serde_json::Value = serde_json::from_str(&row.data)?;
            ensure!(data["_key"] == id && data["physics"]["isAlwaysGlobal"] == 1
                && data["physics"]["canKeepBubbleAlive"] == 0
                && data["destinyServerBallClass"]["classID"] == BALL_CLASS,
                "unexpected structure component for {id}");
            let ty = types.get(id).with_context(|| format!("missing structure {id}"))?;
            let hull = definition(ty, types, dogma).with_context(|| format!("structure {id}"))?;
            ensure!(hulls.insert(id, hull).is_none(), "duplicate structure component {id}");
        }
        for id in DEPLOYABLE_TYPES {
            ensure!(hulls.contains_key(id), "missing structure component {id}");
        }
        Ok(Self { hulls, blocked, beacons: Vec::new() })
    }
}

fn definition(ty: &TypeData, types: &Types, dogma: &Dogma) -> Result<Definition> {
    let group_id = ty.group_id.context("missing group")?;
    ensure!(ty.published == Some(true) && ty.category_id == Some(CATEGORY_STRUCTURE)
        && HULL_GROUPS.contains(&group_id), "not a published dockable hull");
    let deed = ty.attribute(CORE_TYPE).context("missing structureRequiresDeedType")?;
    ensure!(deed > 0.0 && deed <= f64::from(i32::MAX) && deed.fract() == 0.0, "invalid core ID {deed}");
    let core_type_id = deed as i32;
    let core = types.get(core_type_id).context("unknown core type")?;
    ensure!(core.published == Some(true) && core.group_id == Some(CORE_GROUP), "invalid core {core_type_id}");
    let high = ty.attribute(HIGH_SEC).or_else(|| dogma.attribute(HIGH_SEC)?.default_value)
        .context("missing disallowInHighSec")?;
    ensure!(high == 0.0 || high == 1.0, "invalid disallowInHighSec {high}");
    let positive = |value: Option<f64>| value.filter(|n| n.is_finite() && *n > 0.0);
    Ok(Definition {
        type_id: ty.type_id, group_id, core_type_id,
        radius: positive(ty.radius).context("invalid radius")?,
        mass: positive(ty.mass).context("invalid mass")?,
        shield_hp: positive(ty.attribute(ATTR_SHIELD_CAPACITY)).context("invalid shield capacity")?,
        armor_hp: positive(ty.attribute(ATTR_ARMOR_HP)).context("invalid armor HP")?,
        hull_hp: positive(ty.attribute(ATTR_STRUCTURE_HP)).context("invalid hull HP")?,
        disallow_in_high_sec: high == 1.0,
    })
}

#[cfg(test)]
mod tests;
