//! Deployment clearances and the same-ID lifecycle seen by michelle.py.

use super::*;
use infinity_core::consts::{CATEGORY_SHIP, GROUP_MOON};
use marshal::Value;

#[test]
fn refinery_exception_does_not_waive_warp_or_ship_clearance() {
    let site = placement::Site { point: [0.0; 3], radius: 45_000.0, refinery: true };
    let moon = [3_000_000.0, 0.0, 0.0];
    assert!(site.conflicts(GROUP_MOON, 2, moon, 200_000.0, None));
    assert!(!site.conflicts(GROUP_MOON, 2, moon, 200_000.0, Some(site.point)));
    assert!(site.conflicts(GROUP_MOON, 2, site.point, 0.0, None));
    assert!(site.conflicts(25, CATEGORY_SHIP, [50_009.0, 0.0, 0.0], 10.0, None));
    assert!(!site.conflicts(25, CATEGORY_SHIP, [50_010.0, 0.0, 0.0], 10.0, None));
}

#[test]
fn anchor_to_package_preserves_one_root_and_scoop_rejects_late_updates() -> Result<()> {
    let mut row = Structure {
        structure_id: 90_000_001, type_id: 35832, owner_corp_id: 98_000_001,
        solar_system_id: 30_000_001, profile_id: 1, deployed_by: 1, created_at: 100,
        revision: 1, state: 115, upkeep_state: 2, reinforce_weekday: 255, reinforce_hour: 18,
        phase_generation: 1, unanchor_generation: 0, alliance_id: None,
        timer_start: Some(100), timer_end: Some(200), unanchor_at: None,
        core_item_id: None, fuel_expires_at: None, name: "System - Port".into(),
        description: String::new(), x: 120_000.0, y: 20.0, z: 30.0, yaw: 0.0,
    };
    let id = row.structure_id;
    let mut actor = System::new(row.solar_system_id, Arc::default(), 1000);
    let make = |row: &Structure, packaged| projection::ball(row, packaged, 45_000.0, 3e9);
    let first = make(&row, false)?;
    actor.install_structure(first.clone(), Some((100, 1)), false)?;
    row.state = 102;
    row.timer_start = None;
    row.timer_end = None;
    row.unanchor_at = Some(400);
    actor.install_structure(make(&row, false)?, Some((100, 3)), false)?;
    actor.install_structure(first.clone(), Some((100, 1)), false)?;
    let Value::Instance(_, fields) = actor.ball(id).unwrap().slim_item() else { panic!("missing structure slim") };
    assert_eq!(fields.get("state"), Some(&Value::Int(102)));
    assert_eq!(fields.get("timer"), Some(&Value::None));
    assert_eq!(fields.get("unanchoring"), Some(&Value::Int(400)));
    actor.install_structure(make(&row, true)?, Some((100, 3)), true)?;
    let item = actor.ball(id).unwrap();
    assert_eq!(item.pos, first.pos);
    assert!(item.free && actor.structure_clean(item));
    actor.remove_package(id)?;
    actor.install_structure(first, Some((100, 1)), false)?;
    assert!(!actor.contains(id));
    Ok(())
}
