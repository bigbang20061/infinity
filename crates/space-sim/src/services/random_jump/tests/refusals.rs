//! Business refusals preserve the whole fleet and deployment debit boundary.
//! Exact exceptions are compared against socket replies, including tuple args.
use super::*;

fn errors(reply: &fixture::Reply, entries: Vec<Value>) {
    reply.refusal(infinity_core::messages::MSG_RANDOM_JUMP_ERROR, vec![("errors".into(), Value::List(entries))]);
}
fn entry(code: i64, args: Vec<Value>) -> Value { Value::tuple([Value::Int(code), Value::Tuple(args)]) }

fn shield_refusal(reply: &fixture::Reply, method: &str, pilots: &[i64]) {
    errors(reply, pilots.iter().map(|&id| entry(13, vec![Value::Int(id)])).collect());
    // Preserve the wrapped UserError bytes received from the socket.
    let payload = reply.packet.body[2].items().unwrap()[0].as_bytes().unwrap();
    println!("POS_NATIVE {}", serde_json::json!({
        "method":method, "pilots":pilots, "marshal":payload
    }));
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn whole_fleet_refusals_preserve_trace_positions_and_exact_expired_errors() {
    let (db, sde) = fixture::resident().await;
    // Current Noise-5 plus all five SDE-expired historical filament types.
    let types = [53977, 60721, 60723, 83925, 83928, 83929];
    let source = fixture::source(&sde, types[0]);
    let mut f = fixture::new(db, sde.clone(), source, &types, 2, true).await;
    let result = crate::tests::catch_scenario(async {
        let before = f.inventory().await;
        let passenger = f.ships[1].character;
        errors(&f.deploy(0).await, vec![entry(100, vec![Value::Int(passenger)])]);
        assert_eq!(f.inventory().await, before, "missing explicit consent consumes nothing");
        for (index, &ty) in types.iter().enumerate().skip(1) {
            let attrs = attributes::Attributes::read(sde.types.get(ty).unwrap()).unwrap();
            let expiry = attrs.last_jump.unwrap();
            assert!(expiry < infinity_core::time::filetime_now());
            f.deploy(index).await.refusal(infinity_core::messages::MSG_CANT_CONSUME_EXPIRED_JUMP_FILAMENT,
                vec![("filamentType".into(), Value::Int(i64::from(ty))),
                     ("expiryDate".into(), Value::tuple([Value::Int(14), Value::Int(expiry)]))]);
            assert_eq!(f.inventory().await, before);
        }
        f.consent(1, true).await;
        let owner = f.ships[0].character;
        let passenger_ship = f.ships[1].ship;
        let shield = crate::services::effects::tests::fixture::shield;
        let field = shield(&f.world, source, passenger_ship, 500.0).await;
        shield_refusal(&f.deploy(0).await, "ActivateRandomJumpFilament", &[owner, passenger]);
        assert_eq!(f.inventory().await, before);
        assert!(f.world.with(source, move |s| !s.balls().any(|ball|
            ball.owner_id == owner && TRACE_TYPES.contains(&ball.type_id))).await.unwrap());
        f.world.project_starbase(field, true).await.unwrap();
        assert_eq!(f.deploy(0).await.success(), Value::None);
        let trace = f.trace().await;
        let after_debit = f.inventory().await;
        assert_eq!(f.quantity(0).await, 1);
        errors(&f.click(1, trace.id).await, vec![entry(3, vec![Value::Int(passenger)])]);
        errors(&f.click(0, trace.id).await, vec![entry(38, vec![])]);
        f.wait_ready(&trace, types[0]).await;
        // Only the passenger is inside. A repeated click must reacquire the
        // reservation, not return NotActive or consume the paid trace.
        let field = shield(&f.world, source, passenger_ship, 50.0).await;
        for _ in 0..2 {
            shield_refusal(&f.click(0, trace.id).await, "CallComponentFromClient", &[passenger]);
            assert_eq!(f.inventory().await, after_debit);
            assert_eq!(f.trace().await.id, trace.id);
            for ship in &f.ships {
                assert_eq!(f.world.online_session(ship.character).unwrap().system_id, Some(source));
                assert!(f.world.ball(source, ship.ship).await.is_some());
            }
        }
        f.world.project_starbase(field, true).await.unwrap();
        f.consent(1, false).await;
        errors(&f.click(0, trace.id).await, vec![entry(100, vec![Value::Int(passenger)])]);
        assert_eq!(f.inventory().await, after_debit);
        f.consent(1, true).await;
        let attrs = attributes::Attributes::read(sde.types.get(types[0]).unwrap()).unwrap();
        let far = [trace.pos[0] + attrs.radius_m * 2.0, trace.pos[1], trace.pos[2]];
        assert!(crate::services::ship::transition_fixture::place_stopped(&f.world, source, f.ships[1].ship, far).await);
        errors(&f.click(0, trace.id).await, vec![entry(25, vec![Value::Int(passenger), Value::Float(attrs.radius_m)])]);
        assert_eq!(f.inventory().await, after_debit);
        assert!(f.world.ball(source, trace.id).await.is_some(), "failed owner clicks retain the paid trace");
        for ship in &f.ships {
            assert_eq!(f.world.online_session(ship.character).unwrap().system_id, Some(source));
            assert!(f.world.ball(source, ship.ship).await.is_some());
            assert_eq!(infinity_storage::dao::characters::crimewatch::durable_state(&f.db, ship.character).await.unwrap().unwrap().pvp_until, 0);
        }
        // Returning the selected original member to range makes the same paid trace
        // usable; there is no replacement selection or second deployment/debit.
        let ship = f.ships[1].ship;
        let point = f.world.with(source, move |s| {
            let radius = f64::from(s.ball(ship).unwrap().radius);
            crate::services::ship::transition_fixture::approach_candidates(trace.pos, f64::from(trace.radius) + radius + 100.0)
                .find(|&point| crate::services::ship::transition_fixture::pose_clear(s, &[ship], radius, point))
                .expect("collision-clear position inside filament range")
        }).await.unwrap();
        assert!(crate::space::dist(point, trace.pos) <= attrs.radius_m);
        assert!(crate::services::ship::transition_fixture::place_stopped(&f.world, source, ship, point).await);
        assert_eq!(f.click(0, trace.id).await.success().items().unwrap()[1], Value::None);
        f.expect_event(1, "SessionChange", &[]).await;
        assert_eq!(f.quantity(0).await, 1);
        let dest = f.world.online_session(f.ships[0].character).unwrap().system_id;
        assert_ne!(dest, Some(source));
        assert_eq!(f.world.online_session(passenger).unwrap().system_id, dest);
        assert!(f.world.ball(source, trace.id).await.is_none());
    }).await;
    f.finish().await;
    if let Err(error) = result { std::panic::resume_unwind(error); }
}
