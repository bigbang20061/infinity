//! Synthetic startup rows exercise the same joins as the native projections.
use super::*;
use crate::rows::{dogma, types::{AttributeRow, TypeRow}};

fn row(type_id: i32, group_id: i32) -> TypeRow {
    TypeRow {
        type_id, group_id: Some(group_id), category_id: Some(CATEGORY_STRUCTURE),
        published: Some(true), radius: Some(45000.0), mass: Some(3e9),
        name: None, lower_name: None, volume: None, capacity: None, ship_class: None,
        portion_size: None, base_price: None, meta_level: None, market_group_id: None,
        race_id: None, icon_id: None,
    }
}

fn catalogue(change: impl FnOnce(&mut Vec<TypeRow>, &mut Vec<AttributeRow>, &mut Vec<ComponentRow>, &mut Vec<Option<i32>>)) -> Result<Definitions> {
    let mut items = vec![row(56201, CORE_GROUP), row(56207, CORE_GROUP)];
    let mut attrs = Vec::new();
    let mut components = Vec::new();
    for &type_id in DEPLOYABLE_TYPES {
        let group = match type_id {
            35825..=35827 | 77464 | 77465 => 1404,
            35835 | 35836 | 75837 | 75846 | 75847 => 1406,
            _ => 1657,
        };
        items.push(row(type_id, group));
        let restricted = matches!(type_id, 35834 | 40340 | 35827);
        let core = if restricted { 56207.0 } else { 56201.0 };
        for (attribute_id, value) in [(9, 4e6), (263, 3e6), (265, 2e6), (3101, core)] {
            attrs.push(AttributeRow { type_id, attribute_id, value });
        }
        if restricted { attrs.push(AttributeRow { type_id, attribute_id: 1970, value: 1.0 }); }
        let data = serde_json::json!({"_key": type_id, "physics": {"isAlwaysGlobal": 1, "canKeepBubbleAlive": 0},
            "destinyServerBallClass": {"classID": 57}});
        components.push(ComponentRow { key: Some(type_id.to_string()), data: data.to_string() });
    }
    let mut systems = (30000141..30000831).map(Some).collect();
    change(&mut items, &mut attrs, &mut components, &mut systems);
    attrs.sort_by_key(|a| (a.type_id, a.attribute_id));
    let types = Types::from_rows(items, vec![], vec![], attrs, vec![], vec![]);
    let dogma = Dogma::from_rows(vec![dogma::AttributeRow {
        attribute_id: 1970, default_value: Some(0.0), name: None, stackable: None, high_is_good: None,
    }], vec![], vec![]);
    Definitions::from_rows(&types, &dogma, components, systems)
}

#[test]
fn published_variants_use_hull_dogma_and_independent_system_bans() {
    let defs = catalogue(|_, _, rows, _| rows.reverse()).unwrap();
    assert_eq!(HULL_GROUPS.map(|g| defs.hulls.values().filter(|d| d.group_id == g).count()), [13, 5, 5]);
    let palatine = defs.get(40340).unwrap();
    assert!(palatine.disallow_in_high_sec);
    assert_eq!(palatine.core_type_id, 56207);
    let variant = defs.get(75843).unwrap();
    assert!(!variant.disallow_in_high_sec);
    assert_eq!(variant.core_type_id, 56201);
    assert_eq!((variant.shield_hp, variant.armor_hp, variant.hull_hp), (3e6, 2e6, 4e6));
    assert_eq!((variant.radius, variant.mass), (45000.0, 3e9));
    for id in [35837, 35840, 35841, 37534, 81826, 77477] { assert!(defs.get(id).is_none()); }
    assert!(defs.anchor_blocked(30000141));
    assert!(!defs.anchor_blocked(30000140));
}

#[test]
fn cannot_round_a_deed_or_substitute_an_unpublished_or_non_core_type() {
    for value in [56201.5, 35832.0, 99999.0, f64::NAN] {
        assert!(catalogue(|_, attrs, _, _| {
            attrs.iter_mut().find(|a| a.attribute_id == 3101).unwrap().value = value;
        }).is_err());
    }
    assert!(catalogue(|items, _, _, _| items[0].published = Some(false)).is_err());
    assert!(catalogue(|_, attrs, _, _| attrs.retain(|a| a.attribute_id != 3101)).is_err());
}

#[test]
fn mining_exception_requires_a_unique_finite_beacon_for_that_moon() {
    let a = (40000536, [96211746656.3836, 12706037692.8102, -9171791430.7187]);
    let b = (40000539, [1.0, 2.0, 3.0]);
    let defs = Definitions::default().with_beacons(vec![b, a]).unwrap();
    assert_eq!(defs.mining_beacon(a.0), Some(a.1));
    assert_eq!(defs.mining_beacon(40000537), None);
    assert!(Definitions::default().with_beacons(vec![a, b, a]).is_err());
    assert!(Definitions::default().with_beacons(vec![(a.0, [f64::NAN; 3])]).is_err());
}

#[test]
fn rejects_partial_imports_and_invalid_geometry() {
    assert!(catalogue(|_, _, _, systems| { systems.pop(); }).is_err());
    assert!(catalogue(|_, _, _, systems| systems[1] = systems[0]).is_err());
    assert!(catalogue(|_, _, rows, _| { rows.pop(); }).is_err());
    assert!(catalogue(|_, _, rows, _| rows[0].data = "{}".into()).is_err());
    assert!(catalogue(|items, _, _, _| items[2].radius = Some(f64::INFINITY)).is_err());
    assert!(catalogue(|items, _, _, _| items[2].published = Some(false)).is_err());
}
