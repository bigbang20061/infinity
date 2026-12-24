//! Resident authored random-jump destination pools, compiled once at startup.
//! Mirrors `randomJump` location-list selectors and proximity distance dogma.
//! Inputs are explicit server-authored JSON and live SDE map/types/type lists;
//! these are not recovered retail private location lists. Runtime selection,
//! activity weights, graph-distance rules and trace lifecycle belong to callers.
//! Extraction distances use live former-neighbour centroids, never moved origins.

use std::collections::{HashMap, HashSet};
use anyhow::{Context, ensure};
use serde::Deserialize;
use infinity_core::consts::{random_jump::{REGION_POCHVEN, REGION_EXORDIUM, JOVE_REGIONS, METERS_PER_LIGHT_YEAR, ATTR_LOCATION_LIST, ATTR_DISTANCE_MAX, ATTR_LAST_JUMP}, GROUP_RANDOM_JUMP_KEYS, GROUP_TRIGLAVIAN_JUMP_KEYS, ZARZAKH_SYSTEM_ID};
use crate::{map::{Map, SolarSystem}, types::Types, typelists::{TypeLists, INVALID_SHIP_GROUPS_FOR_RANDOM_JUMP}};

/// SDE location-list selectors used by `randomJump` filament dogma.
pub const KRAI_PERUN: i64 = 4510;
/// SDE location-list selector for Krai Svarog.
pub const KRAI_SVAROG: i64 = 4511;
/// SDE location-list selector for Krai Veles.
pub const KRAI_VELES: i64 = 4512;
/// SDE location-list selector for Pochven border systems.
pub const BORDER: i64 = 4513;
/// SDE location-list selector for Pochven internal systems.
pub const INTERNAL: i64 = 4514;
/// SDE location-list selector for Pochven home systems.
pub const HOME: i64 = 4515;
/// SDE location-list selector for Triglavian minor-victory systems.
pub const MINOR_VICTORY: i64 = 4516;
/// SDE location-list selector for proximity extraction.
pub const EXTRACTION: i64 = 4569;
/// SDE location-list selector for Exordium.
pub const EXORDIUM: i64 = 5079;
/// SDE ordinary known-space region range; special regions are outside it.
const ORDINARY_REGIONS: std::ops::RangeInclusive<i64> = 10_000_001..=10_000_069;
/// SDE Pochven constellation IDs in Perun, Svarog, Veles order.
const KRAI_CONSTELLATIONS: [i64; 3] = [20_000_787, 20_000_788, 20_000_789];
/// Authored policy cardinalities validated against SDE build 3653293.
const KRAI_SIZE: usize = 9;
/// Authored Pochven home cardinality, one home per Krai.
const HOME_SIZE: usize = 3;
/// Authored Pochven cross-Krai border cardinality.
const BORDER_SIZE: usize = 6;
/// Authored Pochven internal cardinality, excluding border and home.
const INTERNAL_SIZE: usize = 18;
/// Authored minor-victory cardinality validated against SDE 3653293.
const MINOR_VICTORY_SIZE: usize = 28;
/// SDE Pochven region cardinality.
const POCHVEN_SIZE: usize = 27;
/// SDE Exordium region cardinality.
const EXORDIUM_SIZE: usize = 53;
/// SDE proximity extraction dogma radius in light years.
const EXTRACTION_RADIUS_LY: f64 = 2.5;
/// SDE 3653293 published source counts, including expired historical filaments.
const SOURCE_GROUP_COUNTS: [(i32, usize); 2] = [(GROUP_RANDOM_JUMP_KEYS, 14), (GROUP_TRIGLAVIAN_JUMP_KEYS, 17)];
/// SDE historical Meteor selector; no authored destination pool is provided.
const METEOR: i64 = 4796;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    schema_version: u32,
    source: serde_json::Map<String, serde_json::Value>,
    krai: Vec<Krai>,
    home: Explicit,
    border: Explicit,
    internal: Internal,
    minor_victory: Explicit,
    extraction: Extraction,
    exordium: Regional,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Krai { list_id: i64, region_id: i64, constellation_id: i64 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Explicit { list_id: i64, systems: Vec<i64> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Internal { list_id: i64, region_id: i64, exclude_list_ids: Vec<i64> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Regional { list_id: i64, region_id: i64 }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extraction { list_id: i64, region_id: i64, radius_ly: f64, origins: Vec<Origin> }
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Origin { origin: i64, anchors: Vec<i64> }

/// Validated immutable membership; no production default or empty-pool fallback.
pub struct Pools {
    pools: HashMap<i64, Vec<i64>>,
    extraction: HashMap<i64, Vec<i64>>,
}

impl Pools {
    pub fn from_json(json: &str, map: &Map, types: &Types, lists: &TypeLists) -> anyhow::Result<Self> {
        let definition: Definition = serde_json::from_str(json).context("parsing authored random-jump pools")?;
        ensure!(definition.schema_version == 1 && !definition.source.is_empty(), "unsupported or unattributed random-jump pool schema");
        lists.allowed_groups(INVALID_SHIP_GROUPS_FOR_RANDOM_JUMP)?;
        let mut result = Self { pools: HashMap::new(), extraction: HashMap::new() };
        let pochven = region_systems(map, REGION_POCHVEN)?;
        ensure!(pochven.len() == POCHVEN_SIZE, "Pochven must contain {POCHVEN_SIZE} enabled public systems");
        ensure!(definition.krai.len() == KRAI_CONSTELLATIONS.len(), "random-jump pools require all three Krai");
        for ((list, constellation), row) in [KRAI_PERUN, KRAI_SVAROG, KRAI_VELES].into_iter().zip(KRAI_CONSTELLATIONS).zip(definition.krai) {
            ensure!(row.list_id == list && row.region_id == REGION_POCHVEN && row.constellation_id == constellation,
                "invalid Krai selector for list {list}");
            ensure!(map.constellation(constellation).is_some(), "missing Krai constellation {constellation}");
            let systems = pochven.iter().copied().filter(|id| map.system(*id).is_some_and(|s| s.constellation_id == Some(constellation))).collect();
            result.insert(list, systems, KRAI_SIZE)?;
        }
        for (row, list, count, normal) in [
            (definition.home, HOME, HOME_SIZE, false),
            (definition.border, BORDER, BORDER_SIZE, false),
            (definition.minor_victory, MINOR_VICTORY, MINOR_VICTORY_SIZE, true),
        ] {
            ensure!(row.list_id == list, "invalid explicit random-jump list {list}");
            for &id in &row.systems {
                ensure!(if normal { is_normal_kspace(map, id) } else { is_pochven(map, id) }, "illegal system {id} in random-jump list {list}");
            }
            result.insert(list, row.systems, count)?;
        }
        let internal = definition.internal;
        ensure!(internal.list_id == INTERNAL && internal.region_id == REGION_POCHVEN && internal.exclude_list_ids == [BORDER, HOME], "invalid internal pool selector");
        let excluded: HashSet<_> = internal.exclude_list_ids.iter().flat_map(|id| result.pools[id].iter().copied()).collect();
        ensure!(excluded.len() == BORDER_SIZE + HOME_SIZE, "Pochven home and border pools overlap");
        result.insert(INTERNAL, pochven.iter().copied().filter(|id| !excluded.contains(id)).collect(), INTERNAL_SIZE)?;
        ensure!(definition.exordium.list_id == EXORDIUM && definition.exordium.region_id == REGION_EXORDIUM, "invalid Exordium selector");
        result.insert(EXORDIUM, region_systems(map, REGION_EXORDIUM)?, EXORDIUM_SIZE)?;
        let extraction = definition.extraction;
        ensure!(extraction.list_id == EXTRACTION && extraction.region_id == REGION_POCHVEN && extraction.radius_ly == EXTRACTION_RADIUS_LY,
            "invalid proximity-extraction selector or radius");
        ensure!(extraction.origins.len() == POCHVEN_SIZE, "extraction must cover all {POCHVEN_SIZE} Pochven origins");
        let ordinary: Vec<_> = map.systems().filter(|s| is_normal_kspace(map, s.solar_system_id))
            .map(|s| Ok((s.solar_system_id, coordinates(s)?))).collect::<anyhow::Result<_>>()?;
        let radius = extraction.radius_ly * METERS_PER_LIGHT_YEAR;
        for row in extraction.origins {
            ensure!(is_pochven(map, row.origin), "invalid extraction origin {}", row.origin);
            ensure!(!row.anchors.is_empty(), "extraction origin {} has no anchors", row.origin);
            let mut seen = HashSet::new();
            let mut center = [0.0; 3];
            for anchor in &row.anchors {
                ensure!(seen.insert(*anchor) && is_normal_kspace(map, *anchor), "invalid or duplicate extraction anchor {anchor}");
                let system = map.system(*anchor).context("missing validated extraction anchor")?;
                for (sum, value) in center.iter_mut().zip(coordinates(system)?) { *sum += value / row.anchors.len() as f64; }
            }
            let mut systems: Vec<_> = ordinary.iter().filter(|(_, position)| {
                position.iter().zip(center).map(|(a, b)| (a - b).powi(2)).sum::<f64>() <= radius * radius
            }).map(|(id, _)| *id).collect();
            systems.sort_unstable();
            ensure!(!systems.is_empty(), "extraction origin {} has no legal destinations", row.origin);
            ensure!(result.extraction.insert(row.origin, systems).is_none(), "duplicate extraction origin {}", row.origin);
        }
        ensure!(pochven.iter().all(|id| result.extraction.contains_key(id)), "incomplete Pochven extraction coverage");
        result.validate_sources(types, &definition.source)?;
        Ok(result)
    }

    /// Region/list pools are sorted and unique; unknown selectors are not routed.
    pub fn pool(&self, list: i64) -> Option<&[i64]> { self.pools.get(&list).map(Vec::as_slice) }
    /// Precomputed inclusive-radius destinations for one Pochven origin.
    pub fn extraction(&self, origin: i64) -> Option<&[i64]> { self.extraction.get(&origin).map(Vec::as_slice) }

    fn validate_sources(&self, types: &Types, source: &serde_json::Map<String, serde_json::Value>) -> anyhow::Result<()> {
        let unsupported = source.get("unsupported_lists").and_then(serde_json::Value::as_array);
        ensure!(unsupported.is_some_and(|ids| ids.len() == 1 && ids[0].as_i64() == Some(METEOR)),
            "authored pools must explicitly declare unsupported Meteor membership");
        for (group, count) in SOURCE_GROUP_COUNTS {
            let mut actual = 0;
            for ty in types.iter().filter(|ty| ty.published == Some(true) && ty.group_id == Some(group)) {
                actual += 1;
                let selector = ty.attribute(ATTR_LOCATION_LIST);
                ensure!(selector.is_none_or(|value| value.is_finite() && value > 0.0 && value.fract() == 0.0 && value < i64::MAX as f64),
                    "invalid random-jump location-list dogma on type {}", ty.type_id);
                ensure!(ty.attribute(ATTR_LAST_JUMP).is_none_or(f64::is_finite),
                    "nonfinite random-jump expiry on type {}", ty.type_id);
                match selector.map(|value| value as i64) {
                    Some(EXTRACTION) => ensure!(ty.attribute(ATTR_DISTANCE_MAX) == Some(EXTRACTION_RADIUS_LY),
                        "extraction type {} disagrees with authored radius", ty.type_id),
                    Some(METEOR) => ensure!(ty.attribute(ATTR_LAST_JUMP).is_some(),
                        "unsupported Meteor type {} has no expiry", ty.type_id),
                    Some(list) => ensure!(self.pools.contains_key(&list),
                        "random-jump type {} references missing authored list {list}", ty.type_id),
                    None => ensure!(group == GROUP_RANDOM_JUMP_KEYS,
                        "Triglavian filament {} has no location-list selector", ty.type_id),
                }
            }
            ensure!(actual == count, "random-jump source group {group} contains {actual} published types, expected {count}");
        }
        Ok(())
    }

    fn insert(&mut self, list: i64, mut systems: Vec<i64>, count: usize) -> anyhow::Result<()> {
        systems.sort_unstable();
        ensure!(systems.len() == count && systems.windows(2).all(|pair| pair[0] != pair[1]), "random-jump list {list} must contain {count} unique systems");
        ensure!(self.pools.insert(list, systems).is_none(), "duplicate random-jump list {list}");
        Ok(())
    }
}

/// Ordinary public enabled K-space, excluding special, Jove and hidden regions.
pub fn is_normal_kspace(map: &Map, id: i64) -> bool {
    map.is_public_system(id) && map.is_enabled_system(id) && id != ZARZAKH_SYSTEM_ID
        && map.system(id).is_some_and(|system| system.region_id.is_some_and(|region|
            ORDINARY_REGIONS.contains(&region) && !JOVE_REGIONS.contains(&region))
            && system.security.is_some_and(f64::is_finite))
}

/// Public enabled member of the Pochven region.
pub fn is_pochven(map: &Map, id: i64) -> bool { in_region(map, id, REGION_POCHVEN) }
/// Public enabled member of the Exordium region.
pub fn is_exordium(map: &Map, id: i64) -> bool { in_region(map, id, REGION_EXORDIUM) }
fn in_region(map: &Map, id: i64, region: i64) -> bool {
    map.is_public_system(id) && map.is_enabled_system(id)
        && map.system(id).is_some_and(|s| s.region_id == Some(region))
}
fn region_systems(map: &Map, region: i64) -> anyhow::Result<Vec<i64>> {
    ensure!(map.region(region).is_some(), "missing random-jump region {region}");
    Ok(map.systems().filter(|s| in_region(map, s.solar_system_id, region)).map(|s| s.solar_system_id).collect())
}
fn coordinates(system: &SolarSystem) -> anyhow::Result<[f64; 3]> {
    match [system.x, system.y, system.z] {
        [Some(x), Some(y), Some(z)] if [x, y, z].into_iter().all(f64::is_finite) => Ok([x, y, z]),
        _ => anyhow::bail!("missing or nonfinite system coordinates {}", system.solar_system_id),
    }
}

#[cfg(feature = "test-support")]
#[path = "testing/random_jump.rs"]
pub(crate) mod testing;

#[cfg(all(test, feature = "test-support"))]
mod tests;
