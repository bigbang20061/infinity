//! Real tube transactions and scene transitions across a launch deadline.
use super::fixture::{self, Carrier};
use crate::services::{fighters, starbases::Snapshot};
use crate::space::fighters::{abilities::Target, tubes::READY};
use infinity_storage::dao::fighters as store;
use infinity_core::consts::dogma::EFFECT_EXCLUDED_6485;

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL and published fighter content"]
async fn field_closes_before_launch_then_protects_the_controlled_squadron() {
    if fixture::run_isolated(concat!(module_path!(), "::field_closes_before_launch_then_protects_the_controlled_squadron")) { return; }
    let carrier = Carrier::for_effect(EFFECT_EXCLUDED_6485).await;
    let world = carrier.world(&infinity_config::scheduler::SchedulerConfig::default());
    let (sender, _notices) = tokio::sync::mpsc::unbounded_channel();
    let _pilot = fixture::bind_launch_pilot(&world, &carrier, sender).await;
    let outcome = crate::tests::catch_scenario(async {
        let flag = 159;
        let identity = carrier.identity();
        let ship = carrier.ship;
        let system = carrier.system;
        let bound = fighters::load(&identity, &carrier.db, &world, &carrier.sde,
            carrier.source(), flag, carrier.policy()).await.unwrap();
        let id = bound.squadron;
        carrier.record(id);
        fixture::finish_task(&carrier, &world, flag).await;
        let flags = [flag];
        let launch = || fighters::launch(&identity, &carrier.db, &world, &carrier.sde, &flags);
        assert!(launch().await.unwrap()[0].bound.is_some());
        let (position, corp_id) = world.with(system, move |s| {
            let hull = s.ball(ship).unwrap();
            (hull.pos, hull.corp_id)
        }).await.unwrap();
        let mut tower = Snapshot {
            item_id: 90_000_001, type_id: 12235, system_id: system, corp_id,
            alliance_id: None, harmonic: 345, version: 1, pos_state: 4, pos_timestamp: None,
            position, allow_corp: true, allow_alliance: false, free: false,
            field_id: Some(90_000_002), field_started_ms: Some(5000), password_generation: 1,
            alert_ms: None, hp: [1.0; 3], pos_delay_ms: 0,
        };
        let radius = carrier.sde.starbases.deployable(tower.type_id).unwrap().shield_radius;
        tower.position[0] += radius * 0.75;
        world.project_starbase(tower.clone(), false).await.unwrap();
        fixture::finish_task(&carrier, &world, flag).await;
        assert!(world.ball(system, id).await.is_none());
        let ready = store::tubes::list(&carrier.db, ship).await.unwrap();
        assert!(ready.iter().any(|row| row.squadron_id == Some(id) && row.phase == READY && row.task.is_none()));
        assert_eq!(store::read(&carrier.db, id).await.unwrap().unwrap().state, READY);
        assert!(launch().await.unwrap()[0].bound.is_none());
        assert_eq!(store::tubes::list(&carrier.db, ship).await.unwrap(), ready);

        tower.version += 1;
        tower.position[0] = position[0] + radius;
        world.project_starbase(tower.clone(), false).await.unwrap();
        assert!(launch().await.unwrap()[0].bound.is_some());
        fixture::finish_task(&carrier, &world, flag).await;
        let slot = carrier.policy().fighters().unwrap().carrier.iter().find(|kind| kind.type_id == carrier.fighter_type)
            .unwrap().slots.iter().find(|slot| slot.effect_id == EFFECT_EXCLUDED_6485).unwrap().slot as u8;
        let center = tower.position;
        let outside = Target::Point([center[0] + radius * 2.0, center[1], center[2]]);
        let (fence, before) = world.with(system, move |s| {
            let before = s.installed_squadron(id).unwrap().0.members().to_vec();
            assert!(!s.force_field_protected(id));
            assert!(s.activate_fighter(identity, id, slot, Target::Point(center)).is_none());
            (s.activate_fighter(identity, id, slot, outside).unwrap(), before)
        }).await.unwrap();
        tower.version += 1;
        tower.position[0] -= radius * 0.25;
        world.project_starbase(tower.clone(), false).await.unwrap();
        let tower_id = tower.item_id;
        world.with(system, move |s| {
            assert!(s.force_field_protected(id));
            assert!(!s.force_field_protected(tower_id));
            assert!(s.prepare_fighter_effect(fence, 1000.0).is_none());
            assert!(s.activate_fighter(identity, id, slot, outside).is_none());
            assert_eq!(s.installed_squadron(id).unwrap().0.members(), before.as_slice());
            assert!(!crate::services::effects::aoe::victims(s, tower_id, s.ball(id).unwrap().pos, radius)
                .iter().any(|hit| hit.0 == id));
        }).await.unwrap();
        tower.version += 1;
        tower.allow_corp = false;
        tower.password_generation += 1;
        world.project_starbase(tower, false).await.unwrap();
        world.with(system, move |s| {
            assert!(!s.force_field_allows(id, tower_id));
            assert!(s.inside_force_field_ball(id).is_none());
            let replacement = s.activate_fighter(identity, id, slot, outside).unwrap();
            s.cancel_fighter_admission(replacement);
        }).await.unwrap();
    }).await;
    world.fighters_drain().await;
    fixture::cleanup(&carrier).await;
    if let Err(panic) = outcome { std::panic::resume_unwind(panic); }
}
