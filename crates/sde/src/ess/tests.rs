//! Behavioral checks for reserve-key geography and ESS admission.

use super::*;
use crate::map::SolarSystem;
use super::testing::fixture;

fn system(id: i64, region: i64) -> SolarSystem {
    SolarSystem {
        solar_system_id: id, name: None, constellation_id: None,
        region_id: Some(region), faction_id: None, security: Some(0.0),
        disabled: Some(false), x: None, y: None, z: None,
    }
}


#[test]
fn eligible_systems_select_configured_keys_in_pulse_order() {
    let (rows, map, types, policy) = fixture(vec![
        system(30000004, 10000031), system(30000002, 10000012),
        system(30000003, 10000022), system(30000001, 10000001),
    ]);
    let ess = Ess::from_rows(rows, &map, &types, &policy).unwrap();
    assert_eq!(ess.systems(), &[30000001, 30000002, 30000003, 30000004]);
    assert_eq!(ess.reserve_keys(30000001), &[1, 2]);
    assert_eq!(ess.reserve_keys(30000002), &[3, 4]);
    assert_eq!(ess.reserve_keys(30000003), &[5, 6]);
    assert_eq!(ess.reserve_keys(30000004), &[7, 8]);
    assert!(ess.reserve_keys(30000005).is_empty());
    for system in ess.systems() {
        for (&type_id, pulses) in ess.reserve_keys(*system).iter().zip(PULSES) {
            let key = ess.reserve_key(*system, type_id).unwrap();
            assert_eq!((key.key_type_id, key.total_pulses), (type_id, pulses));
            assert_eq!(key.location_list_id, (*system - 30000001) + 1);
        }
    }
    assert!(ess.reserve_key(30000001, 3).is_none());
    assert!(ess.reserve_key(30000005, 1).is_none());
    assert!(ess.reserve_key(30000001, i64::MAX).is_none());
}

#[test]
fn ess_refuses_non_sovereign_disabled_and_special_space() {
    let mut faction = system(30000001, 10000003);
    faction.faction_id = Some(500001);
    let mut lowsec = system(30000002, 10000003);
    lowsec.security = Some(0.1);
    let mut disabled = system(30000003, 10000003);
    disabled.disabled = Some(true);
    let mut unknown_enabled = system(30000004, 10000003);
    unknown_enabled.disabled = None;
    let mut invalid_security = system(30000005, 10000003);
    invalid_security.security = Some(f64::NAN);
    let (rows, map, types, policy) = fixture(vec![faction, lowsec, disabled, unknown_enabled, invalid_security,
        system(30000006, infinity_core::consts::random_jump::JOVE_REGIONS[0]),
        system(30000007, infinity_core::consts::random_jump::REGION_POCHVEN),
        system(infinity_core::consts::ZARZAKH_SYSTEM_ID, 10000003),
        system(31000001, 10000003)]);
    assert!(map.systems().all(|row| !eligible_system(&map, row.solar_system_id)));
    let ess = Ess::from_rows(rows, &map, &types, &policy).unwrap();
    assert!(ess.systems().is_empty());
    assert!(ess.reserve_keys(30000001).is_empty());
}

#[test]
fn startup_requires_complete_keys_and_coverage_even_with_no_systems() {
    let (mut rows, map, types, policy) = fixture(vec![]);
    assert!(testing::empty().systems().is_empty());
    rows.pop();
    assert!(Ess::from_rows(rows, &map, &types, &policy).is_err());
    let (mut rows, map, types, policy) = fixture(vec![]);
    rows[1].total_pulses = rows[0].total_pulses;
    assert!(Ess::from_rows(rows, &map, &types, &policy).is_err());
    let (rows, map, types, policy) = fixture(vec![system(30000001, 10000050)]);
    assert!(Ess::from_rows(rows, &map, &types, &policy).is_err());
}
