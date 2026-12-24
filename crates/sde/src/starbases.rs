//! Control towers from sde.inv_types, sde.type_attributes and sde_native.controltowerresources.
//! Mirrors eve/client/script/ui/inflight/moonmining.py (resource selection) and
//! eve/client/script/parklife/playerOwned.py (delays). No module fitting, sovereignty
//! discount or reinforcement simulation is applied to these base values.
use std::collections::HashMap;
use anyhow::{Context, Result, ensure};
use infinity_core::consts::{GROUP_CONTROL_TOWER, GROUP_FUEL_BLOCK, dogma::{
    ATTR_ARMOR_HP, ATTR_CPU_OUTPUT, ATTR_POWER_OUTPUT, ATTR_SHIELD_CAPACITY, ATTR_STRUCTURE_HP,
}};
use serde::Deserialize;
use crate::types::{TypeData, Types};

/// SDE inv_types: QA Fuel Control Tower and QA Control Tower, not player equipment.
const QA_FUEL: i32 = 4361;
const QA_TOWER: i32 = 16286;
/// SDE controltowerresources: ordinary and reinforced fuel purposes.
const ONLINE: i32 = 1;
const REINFORCED: i32 = 4;
/// SDE inv_types: Strontium Clathrates.
const STRONTIUM: i32 = 16275;
/// SDE 3653293: distinct faction charters on every non-QA tower.
const CHARTERS: usize = 6;
/// SDE type_attributes: control tower timers, distances and secondary hold.
const ANCHORING_DELAY: i32 = 556;
const ONLINING_DELAY: i32 = 677;
const UNANCHORING_DELAY: i32 = 676;
const TOWER_PERIOD: i32 = 722;
const PROXIMITY_RANGE: i32 = 154;
const MOON_ANCHOR_DISTANCE: i32 = 711;
const MAX_STRUCTURE_DISTANCE: i32 = 650;
const SHIELD_RADIUS: i32 = 680;
const CAPACITY_SECONDARY: i32 = 1233;

#[derive(Debug, Deserialize)]
pub struct Resource {
    #[serde(rename = "resourceTypeID")]
    pub type_id: i32,
    pub purpose: i32,
    pub quantity: i32,
    #[serde(rename = "factionID")]
    pub faction_id: Option<i64>,
    #[serde(rename = "minSecurityLevel")]
    pub min_security_level: Option<f64>,
}

#[derive(Deserialize)]
struct Recipe {
    #[serde(rename = "_key")]
    type_id: i32,
    resources: Vec<Resource>,
}

#[derive(Debug)]
pub struct Tower {
    pub type_id: i32,
    pub anchoring_ms: i64,
    pub onlining_ms: i64,
    pub unanchoring_ms: i64,
    pub period_ms: i64,
    pub fuel_capacity: f64,
    pub strontium_capacity: f64,
    pub radius: f64,
    pub shield_radius: f64,
    pub proximity_range: f64,
    pub moon_anchor_distance: f64,
    pub max_structure_distance: f64,
    pub power_output: f64,
    pub cpu_output: f64,
    pub shield_capacity: f64,
    pub armor_hp: f64,
    pub structure_hp: f64,
    pub resources: Vec<Resource>,
}

#[derive(Default)]
pub struct Definitions {
    towers: HashMap<i32, Tower>,
}

impl Definitions {
    /// All control towers are unpublished. Check coverage against the inventory group instead.
    pub fn from_rows(rows: Vec<(Option<String>, String)>, types: &Types) -> Result<Self> {
        ensure!(!rows.is_empty(), "empty controltowerresources");
        let mut towers = HashMap::with_capacity(rows.len());
        for (key, data) in rows {
            let key = key.context("null controltowerresources key")?;
            let recipe: Recipe = serde_json::from_str(&data)
                .with_context(|| format!("invalid controltowerresources row {key}"))?;
            let id = recipe.type_id;
            ensure!(id > 0 && key == id.to_string(), "tower key {key} disagrees with _key {id}");
            let ty = types.get(id).filter(|t| t.group_id == Some(GROUP_CONTROL_TOWER))
                .with_context(|| format!("not a control tower: {id}"))?;
            let tower = Tower::new(ty, recipe.resources, types)
                .with_context(|| format!("invalid control tower {id}"))?;
            ensure!(towers.insert(id, tower).is_none(), "duplicate control tower {id}");
        }
        for id in types.group_types(GROUP_CONTROL_TOWER) {
            ensure!(towers.contains_key(id), "missing resources for control tower {id}");
        }
        Ok(Self { towers })
    }

    pub fn get(&self, type_id: i32) -> Option<&Tower> {
        self.towers.get(&type_id)
    }

    pub fn deployable(&self, type_id: i32) -> Option<&Tower> {
        self.get(type_id).filter(|_| !matches!(type_id, QA_FUEL | QA_TOWER))
    }
}

fn positive(value: Option<f64>) -> Option<f64> {
    value.filter(|v| v.is_finite() && *v > 0.0)
}

impl Tower {
    fn new(ty: &TypeData, resources: Vec<Resource>, types: &Types) -> Result<Self> {
        let attr = |id| positive(ty.attribute(id)).with_context(|| format!("missing or invalid attribute {id}"));
        let millis = |id| -> Result<i64> {
            let value = attr(id)?;
            ensure!(value.fract() == 0.0 && value <= f64::from(i32::MAX), "invalid delay {id}: {value}");
            Ok(value as i64)
        };
        let tower = Self {
            type_id: ty.type_id,
            anchoring_ms: millis(ANCHORING_DELAY)?,
            onlining_ms: millis(ONLINING_DELAY)?,
            unanchoring_ms: millis(UNANCHORING_DELAY)?,
            period_ms: millis(TOWER_PERIOD)?,
            fuel_capacity: positive(ty.capacity).context("invalid fuel capacity")?,
            strontium_capacity: attr(CAPACITY_SECONDARY)?,
            radius: positive(ty.radius).context("invalid radius")?,
            shield_radius: attr(SHIELD_RADIUS)?,
            proximity_range: attr(PROXIMITY_RANGE)?,
            moon_anchor_distance: attr(MOON_ANCHOR_DISTANCE)?,
            max_structure_distance: attr(MAX_STRUCTURE_DISTANCE)?,
            power_output: attr(ATTR_POWER_OUTPUT)?,
            cpu_output: attr(ATTR_CPU_OUTPUT)?,
            shield_capacity: attr(ATTR_SHIELD_CAPACITY)?,
            armor_hp: attr(ATTR_ARMOR_HP)?,
            structure_hp: attr(ATTR_STRUCTURE_HP)?,
            resources,
        };
        tower.validate_resources(types)?;
        Ok(tower)
    }

    fn validate_resources(&self, types: &Types) -> Result<()> {
        let mut block = false;
        let mut strontium = false;
        let mut charters = 0;
        for (index, resource) in self.resources.iter().enumerate() {
            let id = resource.type_id;
            let previous = &self.resources[..index];
            ensure!(!previous.iter().any(|r| r.type_id == id), "duplicate resource {id}");
            ensure!(id > 0 && resource.quantity > 0, "invalid resource {id} or quantity");
            let ty = types.get(id).with_context(|| format!("unknown resource {id}"))?;
            positive(ty.volume).with_context(|| format!("invalid volume for resource {id}"))?;
            match (resource.purpose, resource.faction_id, resource.min_security_level) {
                (REINFORCED, None, None) if id == STRONTIUM => strontium = true,
                (ONLINE, None, None) if ty.group_id == Some(GROUP_FUEL_BLOCK) => {
                    ensure!(!block, "multiple fuel blocks");
                    block = true;
                }
                (ONLINE, Some(faction), Some(min)) if faction > 0 && (0.0..=1.0).contains(&min) => {
                    ensure!(id != STRONTIUM && ty.group_id != Some(GROUP_FUEL_BLOCK), "invalid charter {id}");
                    ensure!(!previous.iter().any(|r| r.faction_id == Some(faction)), "duplicate charter faction {faction}");
                    charters += 1;
                }
                _ => anyhow::bail!("unsupported resource {resource:?}"),
            }
        }
        ensure!(strontium, "missing strontium");
        ensure!(block == (self.type_id != QA_TOWER), "incorrect fuel block coverage");
        let expected = if matches!(self.type_id, QA_FUEL | QA_TOWER) { 0 } else { CHARTERS };
        ensure!(charters == expected, "expected {expected} charters, found {charters}");
        Ok(())
    }

    /// Base requirements per online cycle. Use unrounded system security; no faction
    /// means no charter. Reinforcement material is never part of this iterator.
    pub fn fuel(&self, security: f64, faction_id: Option<i64>) -> impl Iterator<Item = &Resource> {
        self.resources.iter().filter(move |r| {
            r.purpose == ONLINE && r.faction_id.is_none_or(|id| Some(id) == faction_id)
                && r.min_security_level.is_none_or(|min| security >= min)
        })
    }
}

#[cfg(test)]
mod tests;
