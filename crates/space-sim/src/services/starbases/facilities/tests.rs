//! Facility policy boundaries and durable parent/child transaction tests.
use super::*;
use crate::{db::Db, services::tests::fixture};
use placement::{fits, point, reserve};

#[test]
fn deployment_flags_are_not_ordered_privilege_levels() {
    let rights = |same, allied, roles| Rights { same, allied, roles, divisions: roles };
    for (actor, expected) in [
        (rights(true, false, 0), [false, true, true, false]),
        (rights(true, false, FUEL & !CONFIG), [false, true, true, true]),
        (rights(true, false, ROLE_DIRECTOR), [true; 4]),
        (rights(true, false, CONFIG), [true; 4]),
        (rights(false, true, ROLE_DIRECTOR), [false, false, true, false]),
        (rights(false, false, CONFIG), [false; 4]),
    ] {
        assert_eq!([0, 1, 2, 3].map(|level| actor.allows(level)), expected);
        assert!(!actor.allows(4));
    }
}

#[test]
fn cha_query_take_intersect_even_for_config_and_never_cross_corps() {
    for flag in 115..=121 {
        let query = ROLE_HANGAR_CAN_QUERY_1 << (flag - 115);
        let take = ROLE_HANGAR_CAN_TAKE_1 << (flag - 115);
        let mut actor = Rights { same: true, allied: false, roles: CONFIG, divisions: query };
        assert!(actor.division(flag, false));
        assert!(!actor.division(flag, true));
        actor.divisions |= take;
        assert!(actor.division(flag, true));
        assert!(!actor.division(flag + 1, false));
        assert!(!actor.division(4, false));
        actor.same = false;
        actor.allied = true;
        actor.roles = ROLE_DIRECTOR;
        assert!(!actor.division(flag, true));
    }
}

#[test]
fn outer_center_and_inner_surface_have_distinct_inclusive_boundaries() {
    assert!(fits(65000., 500., 30000., 65000., Some(35000.)));
    assert!(!fits(64999., 500., 30000., 65000., Some(35000.)));
    assert!(!fits(65001., 500., 30000., 65000., Some(35000.)));
    assert!(fits(29500., 500., 30000., 65000., None));
    assert!(!fits(29501., 500., 30000., 65000., None));
    let origin = [1., 2., 3.];
    let tuple = |x| Value::tuple([Value::Float(x), Value::Int(0), Value::Int(0)]);
    assert_eq!(point(&[tuple(0.)], origin).unwrap(), origin);
    assert_eq!(point(&[tuple(-123.)], origin).unwrap(), [-123., 0., 0.]);
    assert!(point(&[tuple(f64::NAN)], origin).is_err());
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and full SDE"]
async fn reservations_permissions_and_orphan_cargo_are_one_transaction() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    assert_eq!(sde.types.iter().filter(|t| released(&sde, t.type_id)).count(), 85);
    for ty in [16867, 24652, 16103] { assert!(!released(&sde, ty)); }
    let owner = fixture::create(&db).await.unwrap();
    let station = sde.map.stations().next().unwrap().station_id;
    let corp = fixture::create_corporation(&db, owner.character, station).await.unwrap();
    let system = sde.map.systems().next().unwrap().solar_system_id;
    let ty = sde.types.iter().find(|t| sde.starbases.deployable(t.type_id).is_some()).unwrap().type_id;
    let pilot = owner.character;
    let scenario = crate::tests::catch_scenario(Box::pin(async {
        // Roll back the complete graph, including both pending job writes.
        let result: Result<(), CallError> = db.transaction(|tx, _: &mut Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
                let p = [10000., 0., 0.];
                let tower = dao::items::creation::positioned(tx, ty, corp, system, p).await.unwrap();
                store::insert(tx, &Tower {
                    item_id: tower, type_id: ty, system_id: system, corp_id: corp,
                    alliance_id: None, moon_id: None, position: p, phase: "free".into(),
                    started_ms: None, due_ms: None, generation: 0, version: 0,
                    settings: serde_json::to_string(&Settings::default()).unwrap(),
                }).await.unwrap();
                store::get(tx, tower, true).await.unwrap().unwrap();
                let mut ids = Vec::new();
                for kind in [17621, 12237] {
                    let id = dao::items::creation::positioned(tx, kind, corp, system, p).await.unwrap();
                    let item = one(tx, &sde, id).await.unwrap();
                    rows::insert(tx, &item, p).await.unwrap();
                    let mut f = rows::get(tx, id, true).await.unwrap().unwrap();
                    f.tower_id = Some(tower);
                    deadlines::change(tx, &mut f, "anchoring", Some(5000)).await.unwrap();
                    assert!(!rows::remove(tx, &f).await.unwrap());
                    deadlines::change(tx, &mut f, "anchored", None).await.unwrap();
                    assert!(rows::set_usage(tx, &f, [2, 3, 1]).await.unwrap());
                    ids.push(id);
                }
                let mut children = rows::children(tx, tower).await.unwrap();
                assert_eq!(children[0].usage, [2, 3, 1]);
                let stale = children[0].clone();
                deadlines::change(tx, &mut children[0], "onlining", Some(3000)).await.unwrap();
                assert!(!rows::set_usage(tx, &stale, [0; 3]).await.unwrap());
                let children = rows::children(tx, tower).await.unwrap();
                assert!(reserve(&sde, [350000., 150.], &children, ids[1]).is_ok());
                assert!(reserve(&sde, [349999., 150.], &children, ids[1]).is_err());
                assert!(reserve(&sde, [350000., 149.], &children, ids[1]).is_err());
                // One assembled frigate is legal, a packaged stack is not.
                let hull=dao::items::creation::positioned(tx, 587, pilot, ids[1], p).await.unwrap();
                let module=dao::items::transfers::insert(tx, 34, pilot, hull, FLAG_CARGO, 10).await.unwrap();
                capacity(tx, &sde, &children[1]).await.unwrap();
                dao::items::transfers::insert(tx, 587, pilot, ids[1], 0, 2).await.unwrap();
                assert!(capacity(tx, &sde, &children[1]).await.is_err());
                let cargo = dao::items::transfers::insert(tx, 34, corp, ids[0], 115, 200_000_000).await.unwrap();
                capacity(tx, &sde, &children[0]).await.unwrap();
                dao::items::transfers::insert(tx, 34, corp, ids[0], 121, 100_000_001).await.unwrap();
                assert!(capacity(tx, &sde, &children[0]).await.is_err());
                // Active battery slots are physical stacks. An in-flight
                // snapshot may replay, but cannot debit another owner's row.
                let gun=dao::items::creation::positioned(tx,16631,corp,system,p).await.unwrap();
                let item=one(tx,&sde,gun).await.unwrap();
                rows::insert(tx,&item,p).await.unwrap();
                let battery=rows::get(tx,gun,true).await.unwrap().unwrap();
                let id=dao::items::transfers::insert(tx,193,corp,gun,27,3).await.unwrap();
                capacity(tx,&sde,&battery).await.unwrap();
                let before=one(tx,&sde,id).await.unwrap();
                let mut batch=store::control::Debits::new();
                batch.insert(id,dao::items::quantities::QuantityChange::new(&before,Some(2)));
                for _ in 0..2 {store::control::settle(tx,&batch).await.unwrap();}
                assert_eq!(one(tx,&sde,id).await.unwrap().quantity,2);
                batch.get_mut(&id).unwrap().owner_id=pilot;
                assert!(store::control::settle(tx,&batch).await.is_err());
                assert_eq!(one(tx,&sde,id).await.unwrap().quantity,2);
                dao::items::transfers::insert(tx,34,corp,gun,27,1).await.unwrap();
                assert!(capacity(tx,&sde,&battery).await.is_err());
                let cancelled = cascade(tx, tower, false).await.unwrap();
                assert_eq!(cancelled.len(), 1);
                assert_eq!(cancelled[0].phase, "anchored");
                assert!(cancelled[0].due_ms.is_none());
                let children = rows::children(tx, tower).await.unwrap();
                assert!(reserve(&sde, [250000., 0.], &children, ids[1]).is_ok());
                let orphans = cascade(tx, tower, true).await.unwrap();
                assert_eq!(orphans.len(), 2);
                assert!(orphans.iter().all(|f| f.tower_id.is_none() && f.usage == [0; 3]));
                assert!(rows::children(tx, tower).await.unwrap().is_empty());
                assert_eq!(one(tx, &sde, cargo).await.unwrap().location_id, ids[0]);
                assert_eq!(one(tx, &sde, hull).await.unwrap().owner_id, pilot);
                assert_eq!(one(tx, &sde, module).await.unwrap().location_id, hull);
                Err::<(), _>(invalid())
            })
        }, |(), _| async { panic!("rollback test committed") }).await;
        assert!(matches!(result, Err(CallError::User { .. })));
    })).await;
    fixture::cleanup_corporation(&db, corp, &[owner.character], 0).await.unwrap();
    fixture::cleanup(&db, owner).await.unwrap();
    if let Err(error) = scenario { std::panic::resume_unwind(error); }
}
