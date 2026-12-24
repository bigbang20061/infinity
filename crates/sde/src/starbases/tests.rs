//! Synthetic inventory and controltowerresources cases for moonmining.py fuel selection.
//! These exercise startup validation without PostgreSQL or live tower state.
use super::*;
use crate::rows::types::{AttributeRow, TypeRow};
use serde_json::json;

fn types(period: f64) -> Types {
    let mut rows = Vec::new();
    let mut attrs = Vec::new();
    for type_id in [12235, 4361, 16286, 4051, 16275, 24592, 24593, 24594, 24595, 24596, 24597] {
        let group_id = match type_id {
            4051 => GROUP_FUEL_BLOCK,
            12235 | 4361 | 16286 => GROUP_CONTROL_TOWER,
            _ => 1,
        };
        rows.push(TypeRow {
            type_id, group_id: Some(group_id), category_id: None, ship_class: None,
            name: None, lower_name: None, mass: None, capacity: Some(140000.0), volume: Some(1.0),
            radius: Some(3394.0), portion_size: None, base_price: None, meta_level: None,
            published: Some(false), market_group_id: None, race_id: None, icon_id: None,
        });
        if group_id == GROUP_CONTROL_TOWER {
            for attribute_id in [9, 11, 48, 154, 263, 265, 556, 650, 676, 677, 680, 711, 722, 1233] {
                let value = match attribute_id {
                    722 => period,
                    1233 => 50000.0,
                    _ => f64::from(attribute_id),
                };
                attrs.push(AttributeRow { type_id, attribute_id, value });
            }
        }
    }
    Types::from_rows(rows, vec![], vec![], attrs, vec![], vec![])
}

fn recipes() -> Vec<(Option<String>, String)> {
    [12235, 4361, 16286].into_iter().map(|id: i32| {
        let mut resources = vec![json!({"purpose":4,"quantity":200,"resourceTypeID":16275})];
        if id != 16286 {
            resources.push(json!({"purpose":1,"quantity":40,"resourceTypeID":4051}));
        }
        if id == 12235 {
            for i in 0..6 {
                resources.push(json!({"purpose":1,"quantity":1,"resourceTypeID":24592+i,
                    "factionID":500001+i,"minSecurityLevel":0.45}));
            }
        }
        (Some(id.to_string()), json!({"_key":id,"resources":resources}).to_string())
    }).collect()
}

#[test]
fn unpublished_towers_keep_qa_recipes_but_only_regular_towers_deploy() {
    let defs = Definitions::from_rows(recipes(), &types(3600000.0)).unwrap();
    for id in [4361, 16286] {
        assert!(defs.deployable(id).is_none());
    }
    assert_eq!(defs.get(4361).unwrap().fuel(1.0, Some(500001)).count(), 1);
    assert_eq!(defs.get(16286).unwrap().resources[0].quantity, 200);
    assert_eq!(defs.get(16286).unwrap().fuel(1.0, None).count(), 0);
    let tower = defs.deployable(12235).unwrap();
    assert_eq!((tower.period_ms, tower.onlining_ms, tower.unanchoring_ms), (3600000, 677, 676));
    assert_eq!((tower.fuel_capacity, tower.strontium_capacity), (140000.0, 50000.0));
    let needs = |sec, faction| tower.fuel(sec, faction).map(|r| (r.type_id, r.quantity)).collect::<Vec<_>>();
    assert_eq!(needs(0.45, Some(500002)), [(4051, 40), (24593, 1)]);
    assert_eq!(needs(0.44999, Some(500002)), [(4051, 40)]);
    assert_eq!(needs(1.0, Some(500099)), [(4051, 40)]);
    assert_eq!(needs(1.0, None), [(4051, 40)]);
}

#[test]
fn rejects_missing_duplicate_or_mismatched_towers_and_invalid_timers() {
    let inventory = types(3600000.0);
    let mut rows = recipes();
    rows.pop();
    assert!(Definitions::from_rows(rows, &inventory).is_err());
    let mut rows = recipes();
    rows.push(rows[0].clone());
    assert!(Definitions::from_rows(rows, &inventory).is_err());
    let mut rows = recipes();
    rows[0].0 = Some("4361".into());
    assert!(Definitions::from_rows(rows, &inventory).is_err());
    for period in [0.0, 1.5, f64::NAN, f64::INFINITY] {
        assert!(Definitions::from_rows(recipes(), &types(period)).is_err());
    }
}

#[test]
fn invalid_or_ambiguous_fuel_cannot_be_silently_ignored() {
    let inventory = types(3600000.0);
    for (index, key, value) in [
        (0, "purpose", json!(1)), (1, "quantity", json!(0)), (1, "purpose", json!(3)),
        (1, "resourceTypeID", json!(999)), (2, "resourceTypeID", json!(24593)),
        (2, "factionID", json!(500002)), (2, "minSecurityLevel", json!(null)),
    ] {
        let mut rows = recipes();
        let mut data: serde_json::Value = serde_json::from_str(&rows[0].1).unwrap();
        data["resources"][index as usize][key] = value;
        rows[0].1 = data.to_string();
        assert!(Definitions::from_rows(rows, &inventory).is_err(), "{index}: {key}");
    }
}
