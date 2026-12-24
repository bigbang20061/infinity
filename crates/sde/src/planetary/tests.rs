//! Synthetic native schematic validation cases.
use super::*;

fn fixture() -> (Definitions, serde_json::Value) {
    let mut defs = Definitions::default();
    defs.pins.insert(11, Pin {
        planet_type_id: 1, group_id: GROUP_PROCESSOR, cpu: 1.0, power: 1.0,
        capacity: 0.0, base_price: 1.0,
    });
    for id in [21, 22, 23] {
        defs.commodities.insert(id, Commodity { volume: 0.5, export_tax: 1.0 });
    }
    (defs, serde_json::json!({
        "_key": 9, "cycleTime": 120, "pins": [11], "types": {
            "21": {"isInput": 1, "quantity": 3}, "22": {"isInput": 0, "quantity": 2},
            "23": {"isInput": 1, "quantity": 4}
        }
    }))
}

#[test]
fn native_id_and_numeric_direction_drive_production() {
    let (mut defs, row) = fixture();
    let data = row.to_string();
    assert!(defs.add_recipe("0", &data).is_err());
    defs.add_recipe("9", &data).unwrap();
    let recipe = &defs.schematics[&9];
    assert_eq!(recipe.cycle_seconds, 120);
    assert_eq!(recipe.inputs, BTreeMap::from([(21, 3), (23, 4)]));
    assert_eq!(recipe.outputs, BTreeMap::from([(22, 2)]));
    assert!(defs.add_recipe("9", &data).is_err());
}

#[test]
fn invalid_schematic_never_enters_the_index() {
    use serde_json::json;
    for (path, value) in [
        ("/cycleTime", json!(0)), ("/pins", json!([11, 11])), ("/pins", json!([12])),
        ("/types/21/quantity", json!(-1)), ("/types/22/isInput", json!(1)),
        ("/types/21/isInput", json!(2)), ("/types/21/isInput", json!(true)),
    ] {
        let (mut defs, mut row) = fixture();
        *row.pointer_mut(path).unwrap() = value;
        assert!(defs.add_recipe("9", &row.to_string()).is_err(), "{row}");
        assert!(defs.schematics.is_empty());
    }
}

#[test]
fn recipes_cannot_run_on_storage_or_consume_unknown_cargo() {
    let (mut defs, row) = fixture();
    defs.pins.get_mut(&11).unwrap().group_id = GROUP_STORAGE;
    assert!(defs.add_recipe("9", &row.to_string()).is_err());
    defs.pins.get_mut(&11).unwrap().group_id = GROUP_PROCESSOR;
    defs.commodities.remove(&21);
    assert!(defs.add_recipe("9", &row.to_string()).is_err());
}
