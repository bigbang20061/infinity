//! Synthetic ESS components exercise startup selection, resident data and rejection.
use super::*;
use crate::{rows::{space_components::ComponentRow, types::TypeRow}, space_components::{ComponentDefinition, SpaceComponents}, types::Types};
use infinity_core::consts::TYPE_ESS;
use serde_json::json;

fn component() -> Value {
    // Authored fixture matching the native shape, not a captured source document.
    json!({
        "_key": TYPE_ESS,
        "essLink": {}, "essBracket": {}, "essRegistration": {},
        "warpDisruption": {"warpDisruptionRange": 75000},
        "proximitySensor": {"tags": [], "detectionRange": 10000},
        "appliedProximityEffects": {"radius": 75000, "delaySeconds": 0,
            "effects": {"4": 1000.0, "2106": 1.0}}
    })
}

#[test]
fn ess_startup_loads_non_deployable_profile_without_published_filter() {
    let types = Types::from_rows(vec![TypeRow {
        type_id: TYPE_ESS, group_id: Some(4079), category_id: Some(2),
        published: Some(false), ship_class: None, name: None, lower_name: None,
        mass: None, capacity: None, volume: None, radius: None, portion_size: None,
        base_price: None, market_group_id: None, race_id: None, icon_id: None, meta_level: None,
    }], vec![], vec![], vec![], vec![], vec![]);
    let selected: Vec<_> = SpaceComponents::component_types(&types).collect();
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].type_id, TYPE_ESS);
    let mut components = SpaceComponents::default();
    let parsed = ComponentDefinition::from_rows(vec![ComponentRow {
        key: Some(TYPE_ESS.to_string()), data: component().to_string(),
    }], selected[0]).unwrap();
    components.insert_definition(TYPE_ESS, parsed);
    let row = components.ess(TYPE_ESS).unwrap();
    assert_eq!((row.field_radius_m, row.link_range_m), (75000.0, 10000.0));
    assert_eq!(row.dbuffs.len(), 2);
    assert!(row.dbuffs.contains(&(4, 1000.0)) && row.dbuffs.contains(&(2106, 1.0)));
    assert!(components.ess(1).is_none());

    let mut data = component();
    data["warpDisruption"]["warpDisruptionRange"] = json!(60000);
    data["appliedProximityEffects"]["radius"] = json!(60000);
    data["proximitySensor"]["detectionRange"] = json!(9000);
    data["appliedProximityEffects"]["effects"]["4"] = json!(700.0);
    let row = definition(&data).unwrap();
    assert_eq!((row.field_radius_m, row.link_range_m), (60000.0, 9000.0));
    assert!(row.dbuffs.contains(&(4, 700.0)));
}

#[test]
fn ess_rejects_inconsistent_field_and_unsupported_sensor_or_delay() {
    let mut data = component();
    data["warpDisruption"]["warpDisruptionRange"] = json!(1);
    assert!(definition(&data).is_err());
    let mut data = component();
    data["proximitySensor"]["tags"] = json!(["ship"]);
    assert!(definition(&data).is_err());
    let mut data = component();
    data["appliedProximityEffects"]["delaySeconds"] = json!(1);
    assert!(definition(&data).is_err());
    let mut data = component();
    data["appliedProximityEffects"]["effects"] = json!({"4": "invalid"});
    assert!(definition(&data).is_err());
}
