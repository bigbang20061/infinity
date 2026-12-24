//! Standalone authored militia catalogue for synthetic SDE fixtures.
//! Builds legal native-shaped inputs through the strict production validator;
//! none of these systems or militia corporation IDs represents captured data.
use super::*;
use crate::map::SolarSystem;

pub fn definitions() -> Definitions {
    let mut map_rows = Vec::new();
    let mut zones = Vec::new();
    let mut next_system = 1_i64;
    for (id, count) in WARZONE_COUNTS {
        let faction = if id == WARZONE_AMARR_MINMATAR { FACTION_AMARR } else { FACTION_CALDARI };
        let mut systems = serde_json::Map::new();
        for _ in 0..count {
            let solar_system_id = next_system;
            next_system += 1;
            map_rows.push(SolarSystem { solar_system_id, name: None, constellation_id: None, region_id: None,
                faction_id: Some(faction), security: None, disabled: Some(false), x: None, y: None, z: None });
            systems.insert(solar_system_id.to_string(), serde_json::Value::Null);
        }
        zones.push(serde_json::json!({"_key": id, "systems": systems}).to_string());
    }
    let map = Map::from_rows(map_rows, vec![], vec![], vec![], vec![], vec![], vec![], vec![]).expect("legal authored militia map");
    let factions = WARFARE_FACTIONS.into_iter().enumerate().map(|(index, id)|
        serde_json::json!({"_key": id, "militiaCorporationID": index + 1}).to_string()).collect();
    Definitions::from_rows(zones, factions, &map).expect("legal authored militia catalogue")
}
