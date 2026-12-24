//! Browser and map results for `eve/client/script/ui/services/structure/structureDirectory.py`.
//! Uses an active structure record and resolved permissions, without a database or Dock command.

use super::*;
use infinity_service::values::value_field;

fn awaiting_core() -> Structure {
    Structure {
        structure_id: 10_000_000_000_001, type_id: 35832, solar_system_id: 30000142,
        owner_corp_id: 10_100_000_000_001, profile_id: 10_350_000_000_001,
        alliance_id: None, deployed_by: 1, fuel_expires_at: None,
        name: "Jita - Haven".into(), description: "<b>Haven</b>".into(),
        x: 125.0, y: -30.0, z: 42.0, yaw: 0.5,
        state: 102, upkeep_state: 2, reinforce_weekday: 255, reinforce_hour: 18,
        timer_start: None, timer_end: None, core_item_id: None, unanchor_at: None,
        created_at: 133_000_000_000_000_000, phase_generation: 3, unanchor_generation: 0, revision: 3,
    }
}

fn round_trip(value: Value) -> Value {
    marshal::loads(&marshal::dumps(&value)).unwrap()
}

#[test]
fn owner_can_manage_but_cannot_dock_even_with_profile_access() {
    let row = awaiting_core();
    let owner = Viewer { owner: Some(row.owner_corp_id), ..Viewer::default() };
    let rows = std::slice::from_ref(&row);
    let Value::Dict(entries) = round_trip(Query::Corporation.reply(rows, &owner)) else { panic!("expected ID dictionary") };
    let [(id, data)] = entries.as_slice() else { panic!("expected the owned structure") };
    assert_eq!(id, &Value::Int(row.structure_id));
    assert_eq!(data.get("profileID"), Some(&Value::Int(row.profile_id)));
    assert_eq!(data.get("timerEnd"), Some(&Value::None));
    assert_eq!(data.get("services"), Some(&Value::Dict(vec![])));
    let info = round_trip(Query::Info(row.structure_id).reply(rows, &owner));
    assert_eq!(value_field(&info, "wars"), Some(&Value::list([])));
    let permitted = Viewer { profiles: BTreeSet::from([row.profile_id]), ..owner };
    assert_eq!(Query::Region.reply(rows, &permitted), Value::Dict(vec![]));
    assert_eq!(Query::System(row.solar_system_id).reply(rows, &permitted), Value::list([]));
    assert_eq!(Query::Requested(vec![row.structure_id]).reply(rows, &permitted), Value::list([]));
}

#[test]
fn local_and_acl_observers_see_position_but_not_management_fields() {
    let row = awaiting_core();
    let rows = std::slice::from_ref(&row);
    let map = Query::Map(row.solar_system_id);
    let info = Query::Info(row.structure_id);
    let description = Query::Description(row.structure_id);
    for viewer in [
        Viewer { in_space: Some(row.solar_system_id), ..Viewer::default() },
        Viewer { profiles: BTreeSet::from([row.profile_id]), ..Viewer::default() },
    ] {
        let points = round_trip(map.reply(rows, &viewer));
        let [point] = points.items().unwrap() else { panic!("expected one map point") };
        assert_eq!(value_field(point, "itemID"), Some(&Value::Int(row.structure_id)));
        assert_eq!(value_field(point, "y"), Some(&Value::Float(row.y)));
        let detail = round_trip(info.reply(rows, &viewer));
        assert_eq!(value_field(&detail, "itemName"), Some(&Value::unicode(row.name.as_str())));
        assert!(value_field(&detail, "profileID").is_none());
        assert!(value_field(&detail, "reinforce_hour").is_none());
        assert_eq!(description.reply(rows, &viewer), Value::unicode(row.description.as_str()));
        assert_eq!(Query::Corporation.reply(rows, &viewer), Value::Dict(vec![]));
    }
    let outsider = Viewer::default();
    assert_eq!(map.reply(rows, &outsider), Value::list([]));
    assert_eq!(info.reply(rows, &outsider), Value::None);
    assert_eq!(description.reply(rows, &outsider), Value::unicode(""));
}
