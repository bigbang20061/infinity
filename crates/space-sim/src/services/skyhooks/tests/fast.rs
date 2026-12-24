//! Real ship.Drop and planetary customs exchange with the production deadline
//! handler. Uses game.customs_offices, planet_orbitals, skyhooks and items;
//! the elapsed production and theft windows belong to the wall-clock flow.
use super::{fixture::Fixture, skyhook_economy, skyhook_fixture, skyhook_runtime};
use crate::services::skyhooks::{self as service, model::Resources};
use infinity_core::time::{filetime_now, filetime_ticks_from_seconds};
use infinity_storage::dao::{customs, items, skyhooks};
use marshal::Value::Int;

pub(super) async fn run(f: &Fixture) {
    let (r, item, private) = skyhook_fixture::deploy_with_refusals(f, 2).await;
    let (_, gantry) = skyhook_fixture::deploy_capacity(f, 2).await;
    let _claim = skyhook_economy::claim_and_acquire(f, &r, item).await;
    // Destruction settles at wall time. Complete it before advancing the
    // other replacement so no reconciliation needs to run backwards.
    let stocks = skyhooks::stocks(&r.db, item).await.unwrap();
    let ty = i32::try_from(stocks[0].type_id).unwrap();
    skyhook_economy::destroy_and_return(f, &r, gantry, ty).await;
    private.check(&r, [item; 2]).await;
    assert_eq!(skyhooks::stocks(&r.db, item).await.unwrap(), stocks);

    let mut notices = skyhook_fixture::online(f, 0);
    let row = skyhooks::read(&r.db, item).await.unwrap().unwrap();
    let due = row.activation_at.unwrap();
    assert!(!row.active && due > filetime_now());
    service::deadlines::advance(&r, item, due).await.unwrap();
    let active = skyhooks::read(&r.db, item).await.unwrap().unwrap();
    assert!(active.active && active.activation_at.is_none());
    let mut first = std::iter::from_fn(|| notices.try_recv().ok())
        .filter_map(|(event, args)| (event == "OnSkyhookFirstActivation").then_some(args));
    let args = first.next().expect("real activation notification");
    assert_eq!(args, [Int(item), Int(row.planet_id)]);
    assert!(first.next().is_none());
    service::route_tests::capture_activation(&args);

    skyhook_runtime::berth(f, &r, item, 2, false).await;
    service::route_tests::personal_exchange(&r, f.identity(2), item).await;
    private.check(&r, [item; 2]).await;

    r.world.flush_positions().await.unwrap();
}

pub(super) async fn refusals(
    f: &Fixture, r: &Resources, pilot: usize, source: i64, planet_id: i64, position: [f64; 3],
) {
    use customs::{ANCHORED, ANCHORING, FREE, GANTRY, INTERBUS, INTERBUS_OWNER, POCO, REINFORCED, UNANCHORING, UPGRADING};
    let system_id = f.ids.systems[0];
    let corp = f.ids.corps[pilot];
    for (owner_id, type_id, state) in [
        (f.ids.corps[0], POCO, ANCHORED),
        (INTERBUS_OWNER, INTERBUS, ANCHORED),
        (corp, GANTRY, FREE),
        (corp, GANTRY, ANCHORING),
        (corp, GANTRY, UNANCHORING),
        (corp, GANTRY, UPGRADING),
        (corp, POCO, REINFORCED),
    ] {
        let item_id = items::creation::positioned(&r.db, type_id, owner_id, system_id, position).await.unwrap();
        let updated_at = filetime_now();
        let due = (!matches!(state, ANCHORED | FREE)).then_some(updated_at + filetime_ticks_from_seconds(3600));
        let office = customs::Office {
            item_id, planet_id, system_id, owner_id, type_id, state, due, generation: 1, updated_at,
            x: position[0], y: position[1], z: position[2],
        };
        assert!(customs::insert(&r.db, &office).await.unwrap());
        if type_id == POCO {
            assert!(customs::configure(&r.db, item_id, &skyhook_fixture::POCO_SETTINGS).await.unwrap());
        }
        r.world.project_customs(office, false).await.unwrap();
        skyhook_fixture::refused(f, r, pilot, source, office).await;
        assert!(customs::remove(&r.db, &office).await.unwrap());
        items::inventory::delete(&r.db, item_id).await.unwrap();
        r.world.project_customs(office, true).await.unwrap();
    }
}

/// The cold hull fixture needs the same reagent planet and a fresh Lua host.
/// Run its existing lethal damage, private cargo, wreck and restart assertions
/// only after the replacement fixture and its actor runtime have been removed.
pub(super) fn combat_loss() {
    let key = "INFINITY_SKYHOOK_FIXTURE_EVIDENCE";
    let evidence = std::path::PathBuf::from(std::env::var_os(key).unwrap()).with_extension("combat.json");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "services::sovereignty::tests::integration::skyhook_persistent_combat_loss_and_restart_player_flow",
            "--ignored", "--test-threads=1", "--nocapture"])
        .env(key, &evidence)
        .status().expect("start real combat loss scenario");
    assert!(status.success(), "combat loss scenario failed: {status}");
    let outcome: serde_json::Value = serde_json::from_slice(
        &std::fs::read(evidence.with_extension("outcome.json")).unwrap(),
    ).unwrap();
    assert_eq!(outcome["scenario_ok"], true);
    assert_eq!(outcome["cleanup_ok"], true);
}
