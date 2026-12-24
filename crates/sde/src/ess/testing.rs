//! Shared synthetic ESS inputs for unit tests and unrelated synthetic SDEs.
//! Mirrors the reserve-key row contract in `dynamicresources/common/ess/data.py`
//! through production map/type/ESS constructors. These are deliberately invented
//! policy inputs, not live quadrant geography or a production empty fallback.

use super::{Ess, GROUP_RESERVE_KEYS, PULSES, QUADRANT_COUNT};
use crate::{map::{Map, Region, SolarSystem}, rows::{ess::ReserveKey, types::TypeRow}, types::Types};
use infinity_core::consts::random_jump::JOVE_REGIONS;

/// Construct no eligible systems while retaining strict production validation.
/// The caller's SDE map and inventory remain independent and unchanged.
pub fn empty() -> Ess {
    let (rows, map, types, policy) = fixture(vec![]);
    Ess::from_rows(rows, &map, &types, &policy).unwrap()
}

/// One synthetic policy authority shared by all ESS test consumers.
pub(super) fn fixture(systems: Vec<SolarSystem>) -> (Vec<ReserveKey>, Map, Types, String) {
    let region_ids: Vec<i64> = (10_000_001..).filter(|id| !JOVE_REGIONS.contains(id))
        .take(super::REGION_COUNT).collect();
    let map = Map::from_rows(systems, region_ids.iter().map(|&region_id| Region {
        region_id, wormhole_class_id: None, nebula_id: None,
    }).collect(), vec![], vec![], vec![], vec![], vec![], vec![]).unwrap();
    let mut rows = Vec::new();
    let mut type_rows = Vec::new();
    let mut quadrants = Vec::new();
    let mut regions = region_ids.into_iter();
    for index in 0..QUADRANT_COUNT {
        let list = i64::try_from(index).unwrap() + 1;
        for (pulse_index, total_pulses) in PULSES.into_iter().enumerate() {
            let type_id = i32::try_from(index * PULSES.len() + pulse_index + 1).unwrap();
            rows.push(ReserveKey { key_type_id: i64::from(type_id), total_pulses, location_list_id: list });
            type_rows.push(TypeRow {
                type_id, group_id: Some(GROUP_RESERVE_KEYS), category_id: None, ship_class: None,
                name: None, lower_name: None, mass: None, capacity: None, volume: None,
                radius: None, portion_size: None, base_price: None, meta_level: None,
                published: Some(true), market_group_id: None, race_id: None, icon_id: None,
            });
        }
        let count = super::REGION_COUNT / QUADRANT_COUNT
            + usize::from(index < super::REGION_COUNT % QUADRANT_COUNT);
        quadrants.push(serde_json::json!({
            "location_list_id": list,
            "description_message_id": list,
            "region_ids": regions.by_ref().take(count).collect::<Vec<_>>(),
        }));
    }
    let policy = serde_json::json!({ "source_build": 1, "quadrants": quadrants }).to_string();
    let types = Types::from_rows(type_rows, vec![], vec![], vec![], vec![], vec![]);
    (rows, map, types, policy)
}
