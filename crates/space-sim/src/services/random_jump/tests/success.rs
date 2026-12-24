//! Needlejack owner deployment and atomic original-client fleet travel.
//! Observes only real resident destination eligibility, never synthetic activity.
use super::*;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn connected_fleet_deploys_trace_and_owner_click_moves_every_original_ship_once() {
    let (db, sde) = fixture::resident().await;
    // SDE Noise-5 and Signal-5, respectively uniform and real activity weighted.
    for ty in [53977, 53984] {
        let source = fixture::source(&sde, ty);
        let mut f = fixture::new(db.clone(), sde.clone(), source, &[ty], 2, true).await;
        let result = crate::tests::catch_scenario(async {
            f.consent(1, true).await;
            let attrs = attributes::Attributes::read(sde.types.get(ty).unwrap()).unwrap();
            assert_eq!(attrs.active_system, ty == 53984);
            let candidates = destination::candidates(&sde, source, f.ships[0].character, &attrs).unwrap();
            let before = f.inventory().await;
            let start = infinity_core::time::filetime_now();
            let deployed = f.deploy(0).await;
            assert_eq!(deployed.success(), Value::None);
            f.expect_event(0, "OnItemChange", &deployed.events).await;
            assert_eq!(f.quantity(0).await, 1);
            let trace = f.trace().await;
            assert_eq!(trace.type_id, 53451, "Needlejack trace type");
            for ship in &f.ships {
                assert_eq!(f.world.online_session(ship.character).unwrap().system_id, Some(source));
                assert!(f.world.ball(source, ship.ship).await.is_some(), "deployment is not travel");
            }
            f.wait_ready(&trace, ty).await;
            let click_start = infinity_core::time::filetime_now();
            let clicked = f.click(0, trace.id).await;
            let response = clicked.success();
            assert_eq!(response.items().unwrap()[1], Value::None, "bound component returns None");
            f.expect_event(0, "SessionChange", &clicked.events).await;
            f.expect_event(1, "SessionChange", &[]).await;
            let end = infinity_core::time::filetime_now();
            let dest = f.world.online_session(f.ships[0].character).unwrap().system_id.unwrap();
            assert!(candidates.contains(&dest));
            assert_ne!(sde.map.system(source).unwrap().region_id, sde.map.system(dest).unwrap().region_id);
            assert!(f.world.ball(source, trace.id).await.is_none());
            let mut pvp = Vec::new();
            for ship in &f.ships {
                assert_eq!(f.world.online_session(ship.character).unwrap().system_id, Some(dest));
                assert!(f.world.ball(source, ship.ship).await.is_none());
                let ball = f.world.ball(dest, ship.ship).await.unwrap();
                assert_ne!(ball.cloak, 0);
                let cloak_ticks = infinity_core::time::filetime_ticks_from_seconds(60);
                assert!((click_start + cloak_ticks..=end + cloak_ticks).contains(&ball.cloak_until));
                let row = db.query_one("SELECT solar_system_id, ship_id FROM game.characters WHERE character_id = $1", &[&ship.character]).await.unwrap();
                assert_eq!(row.get::<_, Option<i64>>("solar_system_id"), Some(dest));
                assert_eq!(row.get::<_, Option<i64>>("ship_id"), Some(ship.ship));
                let durable = infinity_storage::dao::characters::crimewatch::durable_state(&db, ship.character).await.unwrap().unwrap().pvp_until;
                let ticks = infinity_core::time::filetime_ticks_from_seconds(attrs.pvp_seconds.unwrap());
                assert!((start + ticks..=end + ticks).contains(&durable));
                pvp.push(durable);
            }
            assert!(pvp.windows(2).all(|pair| pair[0] == pair[1]), "one transaction commit deadline covers all original owners");
            assert_eq!(f.quantity(0).await, 1, "trace activation must not debit again");
            let mut expected = before;
            for row in &mut expected {
                if row.0 == f.ships[0].items[0] { row.5 -= 1; }
                if f.ships.iter().any(|ship| ship.ship == row.0) { row.3 = dest; }
            }
            assert_eq!(f.inventory().await, expected, "only one filament and the hull locations change");
        }).await;
        f.finish().await;
        if let Err(error) = result { std::panic::resume_unwind(error); }
    }
}
