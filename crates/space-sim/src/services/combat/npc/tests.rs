//! Real-SDE regression: legacy and behavior-carried NPC local repairs match
//! the SDE nominal rate on the existing shared cycle.
use crate::services::fit::Fit;
use infinity_core::time::{filetime_now};
use super::*;
use crate::services::combat::tests::remote_repair_db::{ball, condition};

async fn real_sde() -> (Db, Arc<infinity_sde::Sde>) {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    (db, sde)
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn behavior_shield_repair_uses_real_sde_rate() {
    const NPC_ID: i64 = i64::MIN + 561_899;
    const NPC_TYPE: i32 = 56189; // Stormbringer Disparu Troop.
    let (db, sde) = real_sde().await;
    let data = sde.types.get(NPC_TYPE).expect("SDE carries the NPC type");
    assert!(data.effects().iter().any(|entry| entry.effect_id == infinity_core::consts::dogma::EFFECT_NPC_BEHAVIOR_SHIELD_BOOST));
    assert!(data.attribute(ATTR_ENTITY_SHIELD_BOOST_AMOUNT).is_none());
    assert!(data.attribute(ATTR_ENTITY_SHIELD_BOOST_DURATION).is_none());
    let amount = data.attribute(ATTR_BEHAVIOR_SHIELD_BOOSTER_AMOUNT).expect("behavior amount");
    let duration = data.attribute(ATTR_BEHAVIOR_SHIELD_BOOSTER_DURATION).expect("behavior duration");
    assert_eq!((amount, duration), (220.0, 6000.0));
    let expected = amount * 5000.0 / duration;
    let stats = npc_stats_from_sde(&sde, NPC_TYPE);
    assert_eq!(stats.repairs.2, 5000.0, "shared cycle keeps the existing 5s floor");
    assert!((stats.repairs.0 - expected).abs() < 1e-9 * expected, "shield per shared cycle, got {}", stats.repairs.0);
    assert_eq!(stats.repairs.1, 0.0, "no armor repair source on this type");
    // Live path: real spawn_npc brain -> think -> effects FIFO -> npc_repair.
    let system = 1;
    let world = World::new(db.clone(), sde.clone(), 1);
    let mut npc = ball(NPC_ID, NPC_TYPE, 1_000_127);
    npc.char_id = None;
    world.add_npc_ship(system, npc).await.unwrap();
    let fit = Fit::for_space_type(sde.clone(), NPC_TYPE, Vec::new());
    let ship_stats = ShipStats::from_fit(&fit.dogma, Key::Ship);
    let before = [ship_stats.max[0] * 0.5, ship_stats.max[1], ship_stats.max[2]]; // remaining HP: damaged shield, full armor and hull.
    world.with(system, move |s| s.install_condition(NPC_ID, Condition {
        now: before, stats: ship_stats, shield_at: filetime_now() + 60 * FILETIME_SECOND,
    }, fit)).await.unwrap();
    spawn_npc(db.clone(), world.clone(), system, NPC_ID, NPC_TYPE, None, None).await.unwrap();
    let test_world = world.clone();
    let result = tokio::spawn(async move {
        // Poll through the actor every 100 ms; 4 s covers the staggered first
        // think (under 1 s) and its worker turn, well inside one 5 s cycle.
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(4);
        let repaired = loop {
            assert!(test_world.after(system, 100).await, "system actor stays alive");
            let current = condition(&test_world, system, NPC_ID).await;
            if current.now[0] != before[0] { break current; }
            assert!(tokio::time::Instant::now() < deadline, "no NPC repair within 4 s");
        };
        assert!((repaired.now[0] - (before[0] + expected)).abs() < 1e-9 * expected, "first repair gains exactly one scaled cycle");
        assert_eq!(repaired.now[1..], before[1..], "armor and hull stay full");
        let health = test_world.with(system, move |s| s.ball(NPC_ID).unwrap().health).await.unwrap();
        assert!((health[0] - repaired.now[0] / repaired.stats.max[0]).abs() < 1e-6, "Ball.health follows the repair");
        assert_eq!(health[1..], [1.0, 1.0], "armor and hull health stay full");
    }).await;
    world.remove_ball(system, NPC_ID).await;
    result.unwrap();
}

/// Real legacy and behavior types keep the shared cycle and each layer's own rate.
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn local_repairs_use_real_sde_rates() {
    let (_, sde) = real_sde().await;
    // shield amount/duration, armor amount/duration, then (shield, armor, cycle).
    let samples = [
        (3825, (Some(600.0), Some(10_000.0), Some(1270.0), Some(15_000.0), (900.0, 1270.0, 15_000.0))),
        (2222, (Some(150.0), Some(5_000.0), Some(0.0), Some(10_000.0), (300.0, 0.0, 10_000.0))),
        (85055, (None, None, Some(202.5), Some(4_500.0), (0.0, 225.0, 5_000.0))),
        (13678, (Some(400.0), None, None, None, (400.0, 0.0, 5_000.0))),
        (84460, (Some(100.0), Some(5_000.0), None, None, (100.0, 0.0, 5_000.0))),
        (55016, (None, None, None, None, (100.0 / 3.0, 200.0 / 9.0, 5_000.0))),
    ];
    for (type_id, (shield, shield_ms, armor, armor_ms, expected)) in samples {
        let data = sde.types.get(type_id).expect("SDE carries the NPC type");
        assert_eq!((data.attribute(ATTR_ENTITY_SHIELD_BOOST_AMOUNT), data.attribute(ATTR_ENTITY_SHIELD_BOOST_DURATION),
            data.attribute(ATTR_ENTITY_ARMOR_REPAIR_AMOUNT), data.attribute(ATTR_ENTITY_ARMOR_REPAIR_DURATION)),
            (shield, shield_ms, armor, armor_ms));
        let repairs = npc_stats_from_sde(&sde, type_id).repairs;
        assert!((repairs.0 - expected.0).abs() <= 1e-9 * expected.0.abs().max(1.0), "{type_id} shield");
        assert!((repairs.1 - expected.1).abs() <= 1e-9 * expected.1.abs().max(1.0), "{type_id} armor");
        assert_eq!(repairs.2, expected.2, "{type_id} cycle");
    }
    assert!(sde.types.effects(84460).iter().any(|entry| entry.effect_id == EFFECT_NPC_BEHAVIOR_SHIELD_BOOST));
    assert!(sde.types.effects(3825).iter().all(|entry| entry.effect_id != EFFECT_NPC_BEHAVIOR_SHIELD_BOOST));
    assert!(sde.types.attribute(84460, ATTR_BEHAVIOR_SHIELD_BOOSTER_AMOUNT).is_none());
    assert_eq!((sde.types.attribute(55016, ATTR_BEHAVIOR_SHIELD_BOOSTER_AMOUNT), sde.types.attribute(55016, ATTR_BEHAVIOR_SHIELD_BOOSTER_DURATION),
        sde.types.attribute(55016, ATTR_BEHAVIOR_ARMOR_REPAIRER_AMOUNT), sde.types.attribute(55016, ATTR_BEHAVIOR_ARMOR_REPAIRER_DURATION)),
        (Some(20.0), Some(3_000.0), Some(20.0), Some(4_500.0)));
}

/// The shared rescale preserves the SDE nominal rate: shorter and longer
/// durations both scale; invalid input admits nothing.
#[test]
fn behavior_cycle_amount_table() {
    const C: f64 = 5_000.0;
    for (amount, duration, expected) in [
        (160.0, 5_000.0, 160.0),              // duration == C: unchanged
        (220.0, 6_000.0, 220.0 * C / 6_000.0), // duration > C: shrinks
        (300.0, 2_000.0, 300.0 * C / 2_000.0), // duration < C: grows
    ] {
        assert_eq!(behavior_cycle_amount(Some(amount), Some(duration), C), Some(expected));
    }
    // Two layers with different own durations scale independently.
    assert_eq!(behavior_cycle_amount(Some(4_500.0), Some(9_000.0), C), Some(2_500.0));
    // Missing, non-positive or non-finite inputs admit no behavior amount.
    for (amount, duration) in [(None, Some(5_000.0)), (Some(220.0), None),
        (Some(0.0), Some(5_000.0)), (Some(-1.0), Some(5_000.0)), (Some(f64::NAN), Some(5_000.0)),
        (Some(220.0), Some(0.0)), (Some(220.0), Some(-1.0)), (Some(220.0), Some(f64::INFINITY))] {
        assert_eq!(behavior_cycle_amount(amount, duration, C), None);
    }
    // A typical short legacy duration grows onto the longer shared cycle.
    assert_eq!(behavior_cycle_amount(Some(600.0), Some(10_000.0), 15_000.0), Some(900.0));
    // Overflow stays unadmitted so the caller can keep its original amount.
    assert_eq!(behavior_cycle_amount(Some(f64::MAX), Some(1.0), f64::MAX), None);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn npc_birth_origin_survives_natural_damage_and_remote_repair_checkpoint() {
    use crate::services::combat::tests::remote_repair_db as fixture;
    use crate::services::combat::damage::DamageSource;
    use crate::lua::events::GameEvent;
    use crate::space::combat::RepairSource;
    use infinity_service::facts::FactOrigin;
    use infinity_core::consts::{CATEGORY_ENTITY, CATEGORY_MODULE, CATEGORY_SHIP,
        dogma::{ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP, EFFECT_REMOTE_SHIELD_BOOSTER}};
    let (db, sde) = real_sde().await;
    let ship_type = sde.types.iter().find(|kind| kind.published == Some(true) && kind.category_id == Some(CATEGORY_SHIP)
        && [ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP].iter().all(|attribute| kind.attribute(*attribute).is_some_and(|value| value > 100.0))).unwrap().type_id;
    let npc_type = sde.types.iter().find(|kind| kind.published == Some(true) && kind.category_id == Some(CATEGORY_ENTITY)
        && [ATTR_SHIELD_CAPACITY, ATTR_ARMOR_HP, ATTR_STRUCTURE_HP].iter().all(|attribute| kind.attribute(*attribute).is_some_and(|value| value > 100.0))).unwrap().type_id;
    let module_type = sde.types.iter().find(|kind| kind.published == Some(true) && kind.category_id == Some(CATEGORY_MODULE)
        && kind.effects().iter().any(|effect| effect.effect_id == EFFECT_REMOTE_SHIELD_BOOSTER)).unwrap().type_id;
    let f = fixture::create(&db, ship_type, module_type, 1).await.unwrap();
    let world = World::new(db.clone(), sde.clone(), 1);
    let (notify, _received) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(f.source, notify);
    world.add_ship(1, fixture::ball(f.ship, ship_type, f.source)).await.unwrap();
    let fit = Fit::load_in_space(&db, &world, 1, f.source, f.ship).await.unwrap();
    fixture::install_half(&world, 1, f.ship, fit).await;
    crate::services::tests::fixture::bind_cold(&world, 1, ship_type, &[(f.source, f.ship)]).await;
    let data = sde.types.get(npc_type).unwrap();
    for expected in [FactOrigin::Natural, FactOrigin::Gm, FactOrigin::Unknown] {
        let target = match expected {
            FactOrigin::Natural => spawn(&db, &world, 1, data, 1, [0.0; 3], infinity_core::time::now_ms(), None).await.unwrap(),
            FactOrigin::Gm => spawn_gm(&db, &world, 1, data, 1, [0.0; 3], infinity_core::time::now_ms()).await.unwrap(),
            FactOrigin::Unknown => {
                let id = crate::services::missions::NEXT_NPC_ID.fetch_add(1, Ordering::Relaxed);
                restore(&db, &world, 1, data, 1, id, [0.0; 3], [1.0; 3], None).await.unwrap()
            }
            FactOrigin::Qa => unreachable!(),
        };
        let checkpoint = world.with(1, move |s| {
            assert_eq!(s.combat_fact_origin(target), expected);
            let generation = crate::space::targeting::next_generation();
            let source = s.prepare_combat_source(f.ship, Some(f.module), Some(i64::from(EFFECT_REMOTE_SHIELD_BOOSTER)),
                Some(module_type), FactOrigin::Natural, generation, 1, 1, |_| true).unwrap();
            let damage = DamageSource { attacker_id: Some(f.source), facts: Some(source), ..Default::default() };
            assert!(s.apply_flat_damage(target, 10.0, damage).unwrap().is_some());
            let source = s.prepare_combat_source(f.ship, Some(f.module), Some(i64::from(EFFECT_REMOTE_SHIELD_BOOSTER)),
                Some(module_type), FactOrigin::Natural, generation, 2, 1, |_| true).unwrap();
            assert!(matches!(s.repair_condition(target, 0, 1.0, RepairSource::Remote(source)).unwrap(),
                crate::space::combat::RepairOutcome::Accepted { changed: true }));
            s.retire_combat_source(generation).unwrap();
            crate::space::snapshot::capture_fact_checkpoint(s).unwrap().unwrap()
        }).await.unwrap();
        let actions: Vec<_> = checkpoint.events().filter(|captured| matches!(captured.event, GameEvent::CombatActionsApplied { .. })).collect();
        assert_eq!(actions.len(), 2, "damage and actual positive remote repair");
        let mut natural_actions = 0;
        for captured in &actions {
            let GameEvent::CombatActionsApplied { source, target: victim, context, actions, .. } = &captured.event else { unreachable!() };
            assert_eq!((source.item_id, victim.item_id, context.origin), (f.ship, target, expected));
            assert_eq!(actions.len(), 1);
            if context.origin == FactOrigin::Natural { natural_actions += 1; }
        }
        assert_eq!(natural_actions, if expected == FactOrigin::Natural { 2 } else { 0 });
        world.flush_positions().await.unwrap();
        for captured in actions {
            let key = crate::db::outbox::SourceKey::canonical(captured.event.kind(), captured.identity, captured.ordinal);
            let stored = crate::dao::progress::source(&db, "business", key.as_str()).await.unwrap().expect("durable birth-qualified action");
            assert_eq!(stored.event, captured.event);
        }
        world.remove_ball(1, target).await;
        crate::services::combat::forget_ship(target);
    }
    world.remove_ball(1, f.ship).await;
    world.unregister_pilot_generation(f.source, None);
    world.flush_positions().await.unwrap();
    crate::services::combat::forget_ship(f.ship);
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        crate::services::tests::fixture::cleanup_progress(tx, &[f.account, f.source, f.target], &[f.source, f.target]).await
    }), |(), ()| async { Ok(()) }).await.unwrap();
    fixture::cleanup(&db, f).await.unwrap();
}
