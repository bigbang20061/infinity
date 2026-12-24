//! Deployment boundaries for ui/services/structure/structureDeployment.py.
//! Covers persisted deadlines and physical handoff in both storage and live space.
mod lifecycle;
use super::*;
use jobs::{Deadline, advance};
use management::{hostile, unanchor};

fn installation() -> Structure {
    Structure {
        structure_id: 20, owner_corp_id: 98_000_001, type_id: 35832,
        solar_system_id: 30000142, profile_id: 7, alliance_id: None,
        name: "Jita - Haven".into(), description: String::new(),
        x: 1800.0, y: 84.0, z: -157.0, yaw: 0.4,
        created_at: 1, deployed_by: 4, revision: 1,
        reinforce_weekday: 255, reinforce_hour: 23, state: 115, upkeep_state: 2,
        phase_generation: 1, unanchor_generation: 0,
        timer_start: Some(1), timer_end: Some(1 + 900 * FILETIME_SECOND),
        unanchor_at: None, core_item_id: None, fuel_expires_at: None,
    }
}

#[test]
fn anchor_is_a_relative_vector_and_retains_the_no_weekday_sentinel() {
    let args = [Value::Int(20), Value::Float(480_000.0), Value::Float(-640_000.0),
        Value::Float(0.5), Value::None, Value::unicode("Jita -   Haven  "),
        Value::unicode("<b>Home</b>"), Value::Int(255), Value::Int(23),
        infinity_service::values::keyval(Vec::<(&str, Value)>::new())];
    let parsed = rpc::parse(&args, "Jita").unwrap();
    assert_eq!(parsed.name, "Jita - Haven");
    assert_eq!((parsed.profile, parsed.weekday, parsed.hour), (None, 255, 23));
    for (index, value) in [(1, Value::Int(480_001)), (2, Value::Float(f64::NAN)),
        (3, Value::Float(f64::INFINITY)), (4, Value::Int(0)),
        (5, Value::unicode("Amarr - Haven")), (5, Value::unicode("Jita - XX")),
        (5, Value::unicode("Jita - Amarr - Haven")), (6, Value::unicode("X\nY")),
        (6, Value::unicode("X".repeat(1001))), (7, Value::Int(7)), (8, Value::Int(24)),
        (9, Value::dict([("destinationSolarsystemID", Value::Int(1))]))] {
        let mut invalid_args = args.clone();
        invalid_args[index] = value;
        assert!(rpc::parse(&invalid_args, "Jita").is_err(), "argument {index}");
    }
}

#[test]
fn cold_catch_up_matches_live_boundaries_and_waits_for_a_real_core() {
    let mut live = installation();
    let mut cold = live.clone();
    let first = live.timer_end.unwrap();
    advance(&mut live, first - 1).unwrap();
    assert_eq!(live.state, 115);
    advance(&mut live, first).unwrap();
    assert_eq!((live.state, live.timer_start, live.timer_end), (2, Some(first), Some(first + FILETIME_DAY)));
    advance(&mut live, first + FILETIME_DAY).unwrap();
    advance(&mut cold, first + 30 * FILETIME_DAY).unwrap();
    assert_eq!(live, cold);
    assert_eq!((live.state, live.timer_start, live.timer_end, live.core_item_id), (102, None, None, None));
    assert!(Deadline::phase(&live).is_none());
}

#[test]
fn cancellation_invalidates_only_the_old_unanchor_generation() {
    let mut r = installation();
    assert!(unanchor(&mut r, true, 1).is_err());
    advance(&mut r, 2 * FILETIME_DAY).unwrap();
    let first = unanchor(&mut r, true, 2 * FILETIME_DAY).unwrap();
    assert_eq!(r.unanchor_at, Some(9 * FILETIME_DAY));
    assert!(unanchor(&mut r, false, 9 * FILETIME_DAY).is_err());
    assert_eq!(unanchor(&mut r, false, 9 * FILETIME_DAY - 1).unwrap().id(), first.id());
    assert!(r.unanchor_at.is_none());
    let next = unanchor(&mut r, true, 9 * FILETIME_DAY).unwrap();
    assert_ne!(first.id(), next.id());
    assert_eq!(r.phase_generation, 3);
    r.revision += 1;
    assert_eq!(Deadline::unanchor(&r).unwrap().id(), next.id());
    r.created_at += 1;
    assert_ne!(Deadline::unanchor(&r).unwrap().id(), next.id());
}

#[test]
fn transfer_filters_only_bilateral_hostilities_including_alliances() {
    let war = dao::wars::War { war_id: 1, declared_by: 4, against: 1, declared_at: 5,
        starts_at: 10, finishes_at: Some(20), state: dao::wars::State::Active,
        retracted_at: None, retracted_by: None };
    assert!(hostile(&war, &[1, 2], &[3, 4], 10));
    assert!(hostile(&war, &[3, 4], &[1, 2], 19));
    assert!(!hostile(&war, &[1, 2], &[3, 4], 20));
    assert!(!hostile(&war, &[1, 2], &[3], 15));
}

#[tokio::test]
#[ignore = "requires a dedicated PostgreSQL database"]
async fn unanchor_never_swallows_children_and_scoop_moves_the_same_item_once() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let result = db.transaction(|tx, _: &mut Outbox| Box::pin(async move {
        let mut r = installation();
        r.owner_corp_id = tx.query_one("INSERT INTO game.corporations(name,ticker,creator_id,station_id,created)
            VALUES ('Upwell custody fixture','UWCFT',4,60003760,1) RETURNING corporation_id", &[]).await.unwrap().get("corporation_id");
        r.profile_id = lock_binding(tx, r.owner_corp_id, None, false).await.unwrap().profile_id;
        r.structure_id = tx.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,singleton,name,x,y,z)
            VALUES (35832,$1,$2,0,true,$3,$4,$5,$6) RETURNING item_id",
            &[&r.owner_corp_id, &r.solar_system_id, &r.name, &r.x, &r.y, &r.z]).await.unwrap().get("item_id");
        let id = r.structure_id;
        assert!(store::insert(tx, &r).await.unwrap());
        assert_eq!(store::lock(tx, id).await.unwrap().unwrap(), r);
        advance(&mut r, 2 * FILETIME_DAY).unwrap();
        unanchor(&mut r, true, 2 * FILETIME_DAY).unwrap();
        assert!(store::save(tx, &mut r).await.unwrap());
        let due = r.unanchor_at.unwrap();
        assert!(!store::package(tx, &r, due - 1).await.unwrap());
        let child: i64 = tx.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id)
            VALUES (34,$1,$2,5) RETURNING item_id", &[&r.owner_corp_id, &id]).await.unwrap().get("item_id");
        assert!(!store::package(tx, &r, due).await.unwrap());
        assert_eq!(store::get(tx, id).await.unwrap(), Some(r.clone()));
        tx.execute("DELETE FROM game.items WHERE item_id=$1", &[&child]).await.unwrap();
        assert!(store::package(tx, &r, due).await.unwrap());
        assert!(!store::package(tx, &r, due).await.unwrap());
        let packages = store::packages_by_system(tx, r.solar_system_id).await.unwrap();
        let root = packages.iter().find(|p| p.item_id == id).unwrap();
        assert_eq!((root.x, root.y, root.z, root.owner_id), (r.x, r.y, r.z, r.owner_corp_id));
        for expected in [true, false] {
            assert_eq!(store::scoop(tx, id, r.owner_corp_id, r.solar_system_id, 44, 4).await.unwrap(), expected);
        }
        let items = dao::items::loading::load_items(tx, dao::items::loading::ItemQuery::Id(id)).await.unwrap();
        assert_eq!((items[0].owner_id, items[0].location_id, items[0].quantity, items[0].singleton), (4, 44, 1, false));
        Err::<(), _>(invalid()) // Roll back all fixture rows.
    }), |(), _| async { Ok(()) }).await;
    assert!(matches!(result, Err(CallError::User { .. })));
}
