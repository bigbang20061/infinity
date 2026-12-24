//! Orbital placement and journal.py access boundaries. The inventory scenario exercises
//! game.items, persistent_debris and pi_launches together, not the client's UI.
use super::*;
use infinity_storage::dao::items::loading::{ItemQuery, load_items};

#[test]
fn shell_rejects_obstructions_without_changing_altitude() {
    let centre = [1.0e11, -2.0e11, 3.0e11];
    let radius = 6_400_000.0;
    let first = orbit(41, centre, radius, |_| true).unwrap();
    let alternate = orbit(41, centre, radius, |p| dist(p, first) > 100.0).unwrap();
    assert_ne!(first, alternate);
    assert_eq!(Some(alternate), orbit(41, centre, radius, |p| p != first));
    assert_ne!(Some(first), orbit(42, centre, radius, |_| true));
    for point in [first, alternate] {
        assert!((dist(centre, point) - radius - 1_000_000.0).abs() < 0.001);
    }
    assert!(orbit(41, centre, radius, |_| false).is_none());
    assert!(orbit(41, centre, f64::NAN, |_| true).is_none());
}

#[test]
fn only_the_local_owner_can_reach_a_launch_before_its_deadline() {
    let row = Launch {
        launch_id: 9, item_id: 10, owner_id: 11, planet_id: 12, solar_system_id: 13,
        launch_time: 1, expires_at: 1 + LIFETIME, x: 1.0, y: 2.0, z: 3.0,
    };
    let deadline = 1 + 5 * FILETIME_DAY;
    assert!(authorized(&row, 11, 13, deadline - 1));
    assert!(!authorized(&row, 11, 13, deadline));
    assert!(!authorized(&row, 11, 13, deadline + 1));
    assert!(!authorized(&row, 10, 13, 1));
    assert!(!authorized(&row, 11, 12, 1));
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with real SDE; run serially"]
async fn launch_custody_ends_only_on_final_take() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let fixture = crate::services::tests::fixture::create(&db).await.unwrap();
    let owner = fixture.character;
    let result = crate::tests::catch_scenario(async {
        let system = infinity_storage::dao::characters::ship::current(&db, owner).await.unwrap().unwrap().system.unwrap();
        let planet = sde.map.celestials(system).find(|p| p.group_id == Some(i64::from(GROUP_PLANET))).unwrap().item_id;
        let now = filetime_now();
        let result: Result<(), CallError> = db.transaction(|tx, out: &mut Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
                let goods: BTreeMap<_, _> = sde.planetary.commodities.keys().take(2).map(|&kind| (kind, 2)).collect();
                let kind = *goods.keys().next().unwrap();
                for quantity in [0, -1, i64::MAX] {
                    assert!(create(tx, out, &sde, owner, planet, now, &BTreeMap::from([(kind, quantity)])).await.is_err());
                }
                let row = create(tx, out, &sde, owner, planet, now, &goods).await?;
                launch::insert(tx, &row).await.map_err(db_err)?;
                let item = row.item_id;
                let root = loot_rights::root(tx, item).await.unwrap().unwrap();
                assert_eq!(root.pos, [row.x, row.y, row.z]);
                assert_eq!(root.type_id, TYPE_LAUNCH_CONTAINER);
                assert_eq!(persistent_debris::get(tx, item).await.unwrap().unwrap().expires_at, now + LIFETIME);
                assert_eq!(resolve(tx, owner, system, row.launch_id).await?, item);
                assert!(resolve(tx, owner + 1, system, row.launch_id).await.is_err());
                assert!(access(tx, item, owner, system + 1).await.is_err());
                let cargo = load_items(tx, ItemQuery::Location(item)).await.unwrap();
                assert_eq!(cargo.len(), 2);
                for (index, stack) in cargo.iter().enumerate() {
                    assert_eq!((stack.owner_id, stack.quantity), (owner, goods[&stack.type_id]));
                    inventory::delete(tx, stack.item_id).await.unwrap();
                    assert_eq!(collect(tx, out, item, owner, system).await?, index == 1);
                }
                assert!(launch::by_id(tx, row.launch_id).await.unwrap().is_none());
                assert!(loot_rights::root(tx, item).await.unwrap().is_none());
                assert!(persistent_debris::get(tx, item).await.unwrap().is_none());
                Ok(())
            })
        }, |(), _| async { Ok(()) }).await;
        result.unwrap();
    }).await;
    crate::services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
