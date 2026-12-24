//! Explicit synthetic random-jump support, not captured map or private-list data.
//! Mirrors the `randomJump` selector and extraction-radius input contract through
//! production map/type/list constructors. Empty support is only for unrelated
//! synthetic SDEs; it is never a production fallback or proof of live SDE validity.
use super::*;

pub(crate) fn empty() -> Pools {
    Pools { pools: HashMap::new(), extraction: HashMap::new() }
}

/// Authored IDs and coordinates deliberately separate moved origins from their
/// former-neighbour centroid. Disabling the boundary candidate exercises native
/// map filtering without changing the valid explicit membership lists.
#[cfg(test)]
pub(super) fn fixture(disable_boundary: bool) -> (String, Map, Types, TypeLists) {
    use crate::{map::{Constellation, Region}, rows::{types::{TypeRow, AttributeRow}, typelists::TypeList}};
    use serde_json::json;

    let pochven: Vec<i64> = (30_000_001..30_000_028).collect();
    let ordinary: Vec<i64> = (30_001_001..30_001_029).collect();
    let exordium: Vec<i64> = (30_002_001..30_002_054).collect();
    let boundary = 30_001_101;
    let ordinary_map: Vec<_> = ordinary.iter().copied().chain([boundary]).collect();
    let mut systems = Vec::new();
    for (ids, region) in [(&pochven, REGION_POCHVEN), (&ordinary_map, 10_000_001), (&exordium, REGION_EXORDIUM)] {
        for (index, &id) in ids.iter().enumerate() {
            let position_ly = if region == REGION_POCHVEN { [100.0, 100.0, 100.0] }
                else if region == REGION_EXORDIUM { [200.0, 0.0, 0.0] }
                else { match index {
                    0 => [-1.0, 0.0, 0.0],
                    1 => [1.0, 0.0, 0.0],
                    2 => [400.0, 0.0, 0.0],
                    3 => [0.0, 2.500_001, 0.0],
                    28 => [0.0, 2.5, 0.0],
                    _ => [300.0 + index as f64, 0.0, 0.0],
                }};
            systems.push(SolarSystem {
                solar_system_id: id, name: None,
                constellation_id: (region == REGION_POCHVEN).then(|| KRAI_CONSTELLATIONS[index / KRAI_SIZE]),
                region_id: Some(region), faction_id: None, security: Some(0.5),
                disabled: Some(disable_boundary && id == boundary),
                x: Some(position_ly[0] * METERS_PER_LIGHT_YEAR),
                y: Some(position_ly[1] * METERS_PER_LIGHT_YEAR),
                z: Some(position_ly[2] * METERS_PER_LIGHT_YEAR),
            });
        }
    }
    let map = Map::from_rows(systems,
        [REGION_POCHVEN, 10_000_001, REGION_EXORDIUM].into_iter().map(|region_id| Region {
            region_id, wormhole_class_id: None, nebula_id: None,
        }).collect(),
        KRAI_CONSTELLATIONS.into_iter().map(|constellation_id| Constellation {
            constellation_id, wormhole_class_id: None,
        }).collect(), vec![], vec![], vec![], vec![], vec![]).unwrap();

    let mut rows = Vec::new();
    let mut attrs = Vec::new();
    for (group_id, count) in SOURCE_GROUP_COUNTS {
        for index in 0..count {
            let type_id = group_id * 100 + index as i32;
            rows.push(TypeRow {
                type_id, group_id: Some(group_id), category_id: None, ship_class: None,
                name: None, lower_name: None, mass: None, capacity: None, volume: None,
                radius: None, portion_size: None, base_price: None, meta_level: None,
                published: Some(true), market_group_id: None, race_id: None, icon_id: None,
            });
            let selector = if group_id == GROUP_RANDOM_JUMP_KEYS {
                match index { 0 => Some(EXORDIUM), 1 => Some(METEOR), _ => None }
            } else { Some([KRAI_PERUN, KRAI_SVAROG, KRAI_VELES, BORDER, INTERNAL, HOME, MINOR_VICTORY, EXTRACTION][index % 8]) };
            let mut values = Vec::new();
            if let Some(selector) = selector {
                values.push((ATTR_LOCATION_LIST, selector as f64));
                if selector == EXTRACTION { values.push((ATTR_DISTANCE_MAX, EXTRACTION_RADIUS_LY)); }
                if selector == METEOR { values.push((ATTR_LAST_JUMP, 1.0)); }
            }
            values.sort_unstable_by_key(|(attribute_id, _)| *attribute_id);
            attrs.extend(values.into_iter().map(|(attribute_id, value)| AttributeRow { type_id, attribute_id, value }));
        }
    }
    let types = Types::from_rows(rows, vec![], vec![], attrs, vec![], vec![]);
    let lists = TypeLists::from_rows(&HashSet::from([INVALID_SHIP_GROUPS_FOR_RANDOM_JUMP]), vec![TypeList {
        id: INVALID_SHIP_GROUPS_FOR_RANDOM_JUMP, included_groups: vec![1],
        included_types: vec![], included_categories: vec![], excluded_types: vec![],
        excluded_groups: vec![], excluded_categories: vec![],
    }]).unwrap();
    let krai: Vec<_> = [KRAI_PERUN, KRAI_SVAROG, KRAI_VELES].into_iter().zip(KRAI_CONSTELLATIONS)
        .map(|(list_id, constellation_id)| json!({"list_id": list_id, "region_id": REGION_POCHVEN, "constellation_id": constellation_id})).collect();
    let json = json!({
        "schema_version": 1,
        "source": {"description": "explicitly authored synthetic fixture", "unsupported_lists": [METEOR]},
        "krai": krai,
        "home": {"list_id": HOME, "systems": [pochven[0], pochven[9], pochven[18]]},
        "border": {"list_id": BORDER, "systems": [pochven[1], pochven[2], pochven[10], pochven[11], pochven[19], pochven[20]]},
        "internal": {"list_id": INTERNAL, "region_id": REGION_POCHVEN, "exclude_list_ids": [BORDER, HOME]},
        "minor_victory": {"list_id": MINOR_VICTORY, "systems": ordinary},
        "exordium": {"list_id": EXORDIUM, "region_id": REGION_EXORDIUM},
        "extraction": {"list_id": EXTRACTION, "region_id": REGION_POCHVEN, "radius_ly": EXTRACTION_RADIUS_LY,
            "origins": pochven.iter().map(|origin| json!({"origin": origin, "anchors": [30_001_001, 30_001_002]})).collect::<Vec<_>>()}
    }).to_string();
    (json, map, types, lists)
}
