//! Resident ESS eligibility and reserve-key selection for
//! `dynamicresources/common/ess/data.py` and `dynamicResourceSvc.py`.
//! Startup combines live native reserve keys, map/types and embedded authored
//! quadrant policy, retaining each key's metadata for system-scoped lookup.
//! Region IDs are traced to matching-build localized key descriptions, not
//! reconstructed private location lists. Runtime bank mechanics live elsewhere.

use std::collections::{HashMap, HashSet};
use anyhow::{Result, ensure};
use serde::Deserialize;
use crate::{map::Map, rows::ess::ReserveKey, types::Types};

use infinity_core::consts::{KNOWN_SPACE_SYSTEM_START, WORMHOLE_SYSTEM_START};
/// Authored quadrant policy cardinality from the four SCC key descriptions.
const QUADRANT_COUNT: usize = 4;
/// Authored region coverage from those descriptions in SDE build 3653293.
const REGION_COUNT: usize = 35;
/// SDE reserve keys provide one short and one long key per quadrant.
const KEYS_PER_QUADRANT: usize = 2;
/// SDE `essreservekeys.totalPulses` short and long access counts.
const PULSES: [i64; KEYS_PER_QUADRANT] = [15, 45];
/// SDE inventory group for ESS reserve security keys.
const GROUP_RESERVE_KEYS: i32 = 4102;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    source_build: i64,
    quadrants: Vec<Quadrant>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Quadrant {
    location_list_id: i64,
    description_message_id: i64,
    region_ids: Vec<i64>,
}

/// Validated startup-only model; no default or incomplete production fallback.
pub struct Ess {
    systems: Vec<i64>,
    system_quadrants: HashMap<i64, usize>,
    keys: Vec<Vec<i64>>,
    reserve_key_rows: Vec<ReserveKey>,
}

/// ESS-only sovereign-null eligibility, reusing the shared ordinary-space rule.
/// Existing sovereignty deployment/campaign callers intentionally remain unchanged.
pub fn eligible_system(map: &Map, system: i64) -> bool {
    (KNOWN_SPACE_SYSTEM_START..WORMHOLE_SYSTEM_START).contains(&system)
        && crate::random_jump::is_normal_kspace(map, system)
        && map.system(system).is_some_and(|row|
            row.faction_id.is_none() && row.security.is_some_and(|security| security <= 0.0))
}

impl Ess {
    pub fn from_rows(rows: Vec<ReserveKey>, map: &Map, types: &Types, quadrants: &str) -> Result<Self> {
        let definition: Definition = serde_json::from_str(quadrants)?;
        ensure!(definition.source_build > 0, "ESS quadrant policy requires source-build provenance");
        ensure!(definition.quadrants.len() == QUADRANT_COUNT, "ESS policy must define four quadrants");
        let mut lists = HashMap::new();
        let mut regions = HashMap::new();
        let mut descriptions = HashSet::new();
        for (index, quadrant) in definition.quadrants.iter().enumerate() {
            ensure!(quadrant.location_list_id > 0
                && lists.insert(quadrant.location_list_id, index).is_none(),
                "ESS policy has an invalid or duplicate location list");
            ensure!(quadrant.description_message_id > 0
                && descriptions.insert(quadrant.description_message_id),
                "ESS policy has invalid or duplicate description provenance");
            ensure!(!quadrant.region_ids.is_empty(), "ESS quadrant has no regions");
            for &region in &quadrant.region_ids {
                ensure!(map.region(region).is_some(), "ESS region {region} is absent from the live map");
                ensure!(regions.insert(region, index).is_none(), "ESS region {region} occurs more than once");
            }
        }
        ensure!(regions.len() == REGION_COUNT, "ESS policy must cover exactly 35 distinct regions");
        ensure!(rows.len() == QUADRANT_COUNT * KEYS_PER_QUADRANT, "ESS requires eight live reserve keys");
        let mut seen = HashSet::new();
        let mut keys: Vec<Vec<(i64, i64)>> = (0..QUADRANT_COUNT).map(|_| Vec::new()).collect();
        for row in &rows {
            ensure!(seen.insert(row.key_type_id), "duplicate ESS reserve key {}", row.key_type_id);
            let type_id = i32::try_from(row.key_type_id)?;
            ensure!(types.get(type_id).is_some_and(|ty|
                ty.published == Some(true) && ty.group_id == Some(GROUP_RESERVE_KEYS)),
                "ESS key {} is not a published reserve security key", row.key_type_id);
            let index = *lists.get(&row.location_list_id)
                .ok_or_else(|| anyhow::anyhow!("ESS key {} uses an unknown quadrant", row.key_type_id))?;
            ensure!(PULSES.contains(&row.total_pulses), "ESS key has unsupported total pulses");
            keys[index].push((row.total_pulses, row.key_type_id));
        }
        let mut key_lists = Vec::with_capacity(QUADRANT_COUNT);
        for mut quadrant_keys in keys {
            quadrant_keys.sort_unstable();
            ensure!(quadrant_keys.len() == KEYS_PER_QUADRANT
                && quadrant_keys.iter().map(|key| key.0).eq(PULSES),
                "ESS quadrant must have one 15-pulse and one 45-pulse key");
            key_lists.push(quadrant_keys.into_iter().map(|key| key.1).collect());
        }
        let mut systems = Vec::new();
        let mut system_quadrants = HashMap::new();
        for system in map.systems().filter(|row| eligible_system(map, row.solar_system_id)) {
            let index = system.region_id.and_then(|region| regions.get(&region)).copied()
                .ok_or_else(|| anyhow::anyhow!("eligible ESS system {} has no quadrant", system.solar_system_id))?;
            systems.push(system.solar_system_id);
            system_quadrants.insert(system.solar_system_id, index);
        }
        systems.sort_unstable();
        Ok(Self { systems, system_quadrants, keys: key_lists, reserve_key_rows: rows })
    }

    /// All eligible enabled systems, including those with no bounty activity.
    pub fn systems(&self) -> &[i64] { &self.systems }

    /// Borrow the short/long key pair; non-ESS systems have no keys.
    pub fn reserve_keys(&self, system: i64) -> &[i64] {
        self.system_quadrants.get(&system).map_or(&[], |&index| self.keys[index].as_slice())
    }

    /// Borrow metadata only for a key accepted by this system's quadrant.
    pub fn reserve_key(&self, system: i64, type_id: i64) -> Option<&ReserveKey> {
        if !self.reserve_keys(system).contains(&type_id) { return None; }
        self.reserve_key_rows.iter().find(|row| row.key_type_id == type_id)
    }
}
#[cfg(any(test, feature = "test-support"))]
pub mod testing;


#[cfg(test)]
mod tests;
