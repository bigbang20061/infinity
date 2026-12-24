//! Resident planetary industry data. Native schematics supply recipes; inventory
//! and dogma supply placement restrictions and the legacy extractor projection
//! used by otherPinManager.py. Resource abundance is not part of the SDE.
use std::collections::{BTreeMap, BTreeSet};
use anyhow::{Context, Result, ensure};
use infinity_core::consts::{
    CATEGORY_PLANETARY_COMMODITIES, CATEGORY_PLANETARY_RESOURCES, GROUP_CARGO_CONTAINER,
    GROUP_COMMAND_PINS, GROUP_PLANET,
    dogma::{ATTR_CPU_LOAD, ATTR_CPU_OUTPUT, ATTR_POWER_LOAD, ATTR_POWER_OUTPUT},
};
use serde::Deserialize;
use crate::{dogma::Dogma, types::{TypeData, Types}};

/// SDE inv_groups: legacy extractors (display only).
const GROUP_EXTRACTOR: i32 = 1026;
/// SDE inv_groups: command pins.
pub const GROUP_COMMAND_CENTER: i32 = GROUP_COMMAND_PINS;
/// SDE inv_groups: process facilities.
pub const GROUP_PROCESSOR: i32 = 1028;
/// SDE inv_groups: storage facilities.
pub const GROUP_STORAGE: i32 = 1029;
/// SDE inv_groups: spaceports.
pub const GROUP_SPACEPORT: i32 = 1030;
/// SDE inv_groups: planetary links.
const GROUP_LINK: i32 = 1036;
/// SDE inv_groups: extractor control units.
pub const GROUP_ECU: i32 = 1063;
/// SDE inv_types: planetary link.
pub const TYPE_LINK: i32 = 2280;
/// inventorycommon/const.py: planetary launch container (unpublished).
pub const TYPE_LAUNCH_CONTAINER: i32 = 2263;
/// SDE dogma: harvesterType.
const HARVESTER_TYPE: i32 = 709;
/// SDE dogma: restricted planet type.
const PLANET_TYPE: i32 = 1632;
/// SDE dogma: link bandwidth, per-km power/CPU and level exponents.
const LINK_ATTRIBUTES: [i32; 7] = [ATTR_CPU_LOAD, ATTR_POWER_LOAD, 1631, 1633, 1634, 1635, 1636];
/// SDE dogma: spaceport import cost.
const IMPORT_COST: i32 = 1638;
/// SDE dogma: launch cost on spaceports and command centers.
const EXPORT_COST: i32 = 1639;
/// SDE dogma: command launches use the commodity import multiplier (commandPin.py).
const LAUNCH_MULTIPLIER: i32 = 1640;
/// SDE dogma: spaceport export multiplier.
const EXPORT_MULTIPLIER: i32 = 1641;
/// SDE dogma: ECU per-head CPU and power.
const HEAD_LOAD: [i32; 2] = [1690, 1691];
/// SDE dogma: decay, maximum volume, overlap, noise and area of influence (ecuPin.py).
const ECU_PARAMETERS: [i32; 5] = [1683, 1684, 1685, 1687, 1689];
/// SDE 3653293: distinct colonizable planet types.
const PLANET_COUNT: usize = 8;
/// SDE 3653293: legacy extractor variants per planet type.
const RESOURCES_PER_PLANET: usize = 5;
/// SDE 3653293: native schematics, one per processed commodity.
const RECIPE_COUNT: usize = 68;

pub struct SchematicRow {
    pub key: Option<String>,
    pub data: String,
}

#[derive(Debug, Clone, Default)]
pub struct Definitions {
    pub schematics: BTreeMap<i32, Schematic>,
    /// Planet type -> resource type -> legacy extractor type.
    pub resources: BTreeMap<i32, BTreeMap<i32, i32>>,
    /// Published, buildable pins only. Links are separate network edges.
    pub pins: BTreeMap<i32, Pin>,
    pub commodities: BTreeMap<i32, Commodity>,
}

#[derive(Debug, Clone, Default)]
pub struct Schematic {
    pub cycle_seconds: i64,
    pub pins: BTreeSet<i32>,
    pub inputs: BTreeMap<i32, i64>,
    pub outputs: BTreeMap<i32, i64>,
}

#[derive(Debug, Clone, Copy)]
pub struct Pin {
    pub planet_type_id: i32,
    pub group_id: i32,
    /// Base output for command centers; load for all other pins.
    pub cpu: f64,
    pub power: f64,
    pub capacity: f64,
    pub base_price: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct Commodity {
    pub volume: f64,
    /// Per-unit taxable value for command center launches, before pin cost and tax rate.
    pub export_tax: f64,
}

#[derive(Deserialize)]
struct Recipe {
    #[serde(rename = "_key")]
    id: i32,
    #[serde(rename = "cycleTime")]
    seconds: i32,
    pins: Vec<i32>,
    types: BTreeMap<String, Material>,
}

#[derive(Deserialize)]
struct Material {
    #[serde(rename = "isInput")]
    input: u8,
    quantity: i32,
}

fn positive(value: Option<f64>) -> Result<f64> {
    value.filter(|v| v.is_finite() && *v > 0.0).context("expected a finite positive value")
}

fn attribute(ty: &TypeData, id: i32) -> Result<f64> {
    positive(ty.attribute(id)).with_context(|| format!("PI type {} attribute {id}", ty.type_id))
}

fn reference(ty: &TypeData, id: i32) -> Result<i32> {
    let value = attribute(ty, id)?;
    ensure!(value == f64::from(value as i32), "PI type {} invalid reference {id}: {value}", ty.type_id);
    Ok(value as i32)
}

impl Definitions {
    pub fn from_rows(types: &Types, dogma: &Dogma, rows: Vec<SchematicRow>) -> Result<Self> {
        let link = types.get(TYPE_LINK).context("missing PI link")?;
        ensure!(link.group_id == Some(GROUP_LINK) && link.published == Some(true), "invalid PI link");
        for id in LINK_ATTRIBUTES {
            attribute(link, id)?;
        }
        let container = types.get(TYPE_LAUNCH_CONTAINER).context("missing PI launch container")?;
        ensure!(container.group_id == Some(GROUP_CARGO_CONTAINER), "invalid PI launch container");
        positive(container.capacity).context("PI launch container capacity")?;

        let mut defs = Self::default();
        for ty in types.iter() {
            if matches!(ty.category_id, Some(CATEGORY_PLANETARY_RESOURCES | CATEGORY_PLANETARY_COMMODITIES)) {
                let commodity = Commodity {
                    volume: positive(ty.volume).with_context(|| format!("PI volume {}", ty.type_id))?,
                    export_tax: attribute(ty, LAUNCH_MULTIPLIER)?,
                };
                attribute(ty, EXPORT_MULTIPLIER)?;
                defs.commodities.insert(ty.type_id, commodity);
            }
        }
        for group in [GROUP_EXTRACTOR, GROUP_COMMAND_CENTER, GROUP_PROCESSOR, GROUP_STORAGE, GROUP_SPACEPORT, GROUP_ECU] {
            for &id in types.group_types(group) {
                let ty = types.get(id).with_context(|| format!("missing PI type {id}"))?;
                if group != GROUP_EXTRACTOR && ty.published != Some(true) {
                    continue;
                }
                let planet = reference(ty, PLANET_TYPE)?;
                ensure!(types.get(planet).and_then(|t| t.group_id) == Some(GROUP_PLANET), "PI type {id} invalid planet {planet}");
                if group == GROUP_EXTRACTOR {
                    let resource = reference(ty, HARVESTER_TYPE)?;
                    ensure!(types.get(resource).and_then(|t| t.category_id) == Some(CATEGORY_PLANETARY_RESOURCES), "invalid PI resource {resource}");
                    let resources = defs.resources.entry(planet).or_default();
                    ensure!(resources.insert(resource, id).is_none(), "duplicate PI resource {planet}/{resource}");
                } else {
                    let pin = Pin::load(ty, group, planet, dogma).with_context(|| format!("PI pin {id}"))?;
                    defs.pins.insert(id, pin);
                }
            }
        }
        for row in rows {
            let key = row.key.context("missing native schematic key")?;
            defs.add_recipe(&key, &row.data).with_context(|| format!("PI schematic {key}"))?;
        }
        defs.validate_coverage()?;
        Ok(defs)
    }

    fn add_recipe(&mut self, key: &str, data: &str) -> Result<()> {
        let recipe: Recipe = serde_json::from_str(data)?;
        ensure!(recipe.id > 0 && key == recipe.id.to_string(), "native key mismatch");
        ensure!(!self.schematics.contains_key(&recipe.id), "duplicate schematic");
        ensure!(recipe.seconds > 0 && !recipe.pins.is_empty(), "invalid cycle or empty pins");
        let mut schematic = Schematic { cycle_seconds: recipe.seconds.into(), ..Schematic::default() };
        for pin in recipe.pins {
            ensure!(self.pins.get(&pin).is_some_and(|p| p.group_id == GROUP_PROCESSOR), "invalid processor {pin}");
            ensure!(schematic.pins.insert(pin), "duplicate processor {pin}");
        }
        for (raw, material) in recipe.types {
            let id: i32 = raw.parse()?;
            ensure!(id > 0 && raw == id.to_string() && self.commodities.contains_key(&id), "invalid commodity {raw}");
            ensure!(material.quantity > 0 && material.input <= 1, "invalid material {id}");
            let side = if material.input == 1 { &mut schematic.inputs } else { &mut schematic.outputs };
            side.insert(id, material.quantity.into());
        }
        ensure!(!schematic.inputs.is_empty() && schematic.outputs.len() == 1, "invalid input/output sets");
        self.schematics.insert(recipe.id, schematic);
        Ok(())
    }

    fn validate_coverage(&self) -> Result<()> {
        ensure!(self.resources.len() == PLANET_COUNT, "incomplete PI planet coverage");
        let mut available = BTreeSet::new();
        for (&planet, resources) in &self.resources {
            ensure!(resources.len() == RESOURCES_PER_PLANET, "invalid resource count on {planet}");
            available.extend(resources.keys().copied());
            for group in [GROUP_COMMAND_CENTER, GROUP_STORAGE, GROUP_SPACEPORT, GROUP_ECU] {
                let count = self.pins.values().filter(|p| p.planet_type_id == planet && p.group_id == group).count();
                ensure!(count == 1, "expected one published PI group {group} on {planet}");
            }
        }
        ensure!(self.schematics.len() == RECIPE_COUNT, "incomplete PI schematic table");
        let mut processors = BTreeSet::new();
        for recipe in self.schematics.values() {
            processors.extend(recipe.pins.iter().copied());
            for &product in recipe.outputs.keys() {
                ensure!(available.insert(product), "duplicate or raw PI product {product}");
            }
        }
        ensure!(available.len() == self.commodities.len(), "unobtainable PI commodities");
        for (&id, pin) in &self.pins {
            ensure!(self.resources.contains_key(&pin.planet_type_id), "unsupported planet for pin {id}");
            if pin.group_id == GROUP_PROCESSOR {
                ensure!(processors.contains(&id), "no schematics for processor {id}");
            }
        }
        Ok(())
    }
}

impl Pin {
    fn load(ty: &TypeData, group_id: i32, planet_type_id: i32, dogma: &Dogma) -> Result<Self> {
        let (cpu, power) = if group_id == GROUP_COMMAND_CENTER {
            (ATTR_CPU_OUTPUT, ATTR_POWER_OUTPUT)
        } else {
            (ATTR_CPU_LOAD, ATTR_POWER_LOAD)
        };
        if group_id == GROUP_ECU {
            for id in HEAD_LOAD {
                attribute(ty, id)?;
            }
            for id in ECU_PARAMETERS {
                let value = ty.attribute(id).or_else(|| dogma.attribute(id)?.default_value);
                positive(value).with_context(|| format!("ECU parameter {id}"))?;
            }
        }
        if group_id == GROUP_SPACEPORT {
            attribute(ty, IMPORT_COST)?;
        }
        if matches!(group_id, GROUP_COMMAND_CENTER | GROUP_SPACEPORT) {
            attribute(ty, EXPORT_COST)?;
        }
        let capacity = if matches!(group_id, GROUP_COMMAND_CENTER | GROUP_SPACEPORT | GROUP_STORAGE) {
            positive(ty.capacity).context("capacity")?
        } else {
            0.0
        };
        Ok(Self {
            planet_type_id, group_id, cpu: attribute(ty, cpu)?, power: attribute(ty, power)?,
            capacity, base_price: positive(ty.base_price).context("base price")?,
        })
    }
}

#[cfg(test)]
mod tests;
