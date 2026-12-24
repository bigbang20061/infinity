//! Dedicated SDE database: exercise the actual cold-load transaction and a
//! second registration of the same system, not a synthetic scene replacement.
use super::*;
use infinity_storage::dao::customs::{self as store, ANCHORED, INTERBUS_OWNER};

impl System {
    pub(in crate::space) fn set_test_customs(&mut self, row: Office) {
        self.customs.rows.insert(row.item_id, row);
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn interbus_survives_unload_without_duplicate_orbits() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let world = World::new(db, sde, 0);
    // Jita has no belts, so belt NPCs cannot prevent the unload.
    let system = 30_000_142;
    world.system(system).await.unwrap();
    let first = store::system(world.db(), system).await.unwrap();
    let office = *first.iter().find(|o| o.type_id == INTERBUS).unwrap();
    assert_eq!(office.owner_id, INTERBUS_OWNER);
    assert_eq!(world.unload_idle_systems().await.unwrap().unloaded, 1);
    world.system(system).await.unwrap();
    let again = store::system(world.db(), system).await.unwrap();
    assert_eq!(again.len(), first.len());
    assert!(first.iter().all(|o| again.contains(o)));
    world.with(system, move |actor| {
        let ball = actor.ball(office.item_id).unwrap();
        assert!(ball.global && !ball.free && actor.is_damage_immune(ball.id));
        assert_eq!(ball.pos, [office.x, office.y, office.z]);
        let planet = actor.ball(office.planet_id).unwrap();
        assert!((dist(planet.pos, ball.pos) - f64::from(planet.radius) - 1_000_000.0).abs() < 0.01);
        let Value::Instance(_, fields) = ball.slim_item() else { panic!("missing orbital slim") };
        assert_eq!(fields.get("corpID"), Some(&Value::Int(INTERBUS_OWNER)));
        assert_eq!(fields.get("planetID"), Some(&Value::Int(office.planet_id)));
        assert_eq!(fields.get("orbitalState"), Some(&Value::Int(i64::from(ANCHORED))));
        assert_eq!(fields.get("orbitalTimestamp"), Some(&Value::None));
    }).await.unwrap();
}

#[test]
fn overkill_stops_at_quarter_shield_but_cannot_rearm_at_the_threshold() {
    use crate::services::combat::groups_health::ShipStats;
    crate::tests::init_config();
    let mut actor = System::default();
    let office = Office { item_id: 8, system_id: 1, planet_id: 2, owner_id: 98_000_001,
        type_id: POCO, state: ANCHORED, generation: 1, due: None, updated_at: 1,
        x: 0.0, y: 0.0, z: 0.0 };
    actor.set_test_customs(office);
    let mut hp = Condition { now: [0.0; 3], shield_at: 1, stats: ShipStats {
        max: [100.0; 3], resonance: [[1.0; 4]; 3], shield_tau_ms: 1e6, shield_uniformity: 1.0,
    } };
    let mut layers = [50.0, 90.0, 80.0];
    let mut armor = [90.0, 0.0, 0.0, 0.0];
    actor.customs_clamp_plan(8, layers, &mut hp, &mut layers, &mut armor);
    assert_eq!(hp.now, [25.0, 90.0, 80.0]);
    assert_eq!(layers, [25.0, 0.0, 0.0]);
    assert_eq!(armor, [0.0; 4]);
    let previous = hp.now;
    hp.now[0] = 0.0;
    actor.customs_clamp_plan(8, previous, &mut hp, &mut layers, &mut armor);
    assert_eq!(hp.now[0], 0.0);
}
