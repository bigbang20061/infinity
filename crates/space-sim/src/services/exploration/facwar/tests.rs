//! Real retained-content scene consumers. Each scenario needs its own process
//! and dedicated database; no actor-only fake hub or synthetic dungeon is used.
use super::*;

pub(in crate::services) async fn scene_fixture() -> (Db, Arc<World>, i64) {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    crate::services::facwar::seed(&db, &sde).await.unwrap();
    let occupation = crate::services::facwar::occupation::snapshot(&db).await.unwrap();
    // A previous scenario may have already killed the persistent defenders.
    let mut frontline = None;
    for candidate in crate::services::facwar::occupation::frontlines(&sde, &occupation) {
        if rows::load(&db, candidate).await.unwrap().is_empty() {
            frontline = Some(candidate);
            break;
        }
    }
    let system = frontline.expect("unused real warzone frontline");
    let world = World::new(db.clone(), sde.clone(), 0);
    let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    crate::services::tests::fixture::start_content_host(&config, &db, &sde, &world).await;
    world.system(system).await.unwrap();
    ensure_loaded(&db, &world, system).await.unwrap();
    (db, world, system)
}

#[cfg(feature = "tests-combat")]
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL, imported SDE and external flock"]
async fn lazy_scanner_arrival_spawns_real_defenders_but_removal_does_not_clear_them() {
    let (db, world, system) = scene_fixture().await;
    let sites = system_sites(system);
    let definitions = policy(None).unwrap();
    let site = sites.iter().find(|site| site.dungeon_id.and_then(|id| definitions.site(id)).is_some_and(|definition| definition.tier == crate::lua::content::fw_complexes::Tier::Scout)).unwrap().clone();
    assert_eq!(scan_result_position(&db, system, 1, &site.target).await.unwrap(), Some(site.pos));
    let before = rows::load(&db, system).await.unwrap();
    ensure_loaded(&db, &world, system).await.unwrap();
    assert_eq!(rows::load(&db, system).await.unwrap().iter().map(|row| row.site_id).collect::<Vec<_>>(),
        before.iter().map(|row| row.site_id).collect::<Vec<_>>(), "lazy discovery does not duplicate identities");
    let id = site.id;
    let gated = world.with(system, move |s| s.facwar_state.sites[&id].gate.is_some()).await.unwrap();
    if gated {
        arrive(&db, &world, system, id, false).await.unwrap();
        assert!(world.with(system, move |s| s.facwar_state.sites[&id].npcs.is_empty()).await.unwrap());
    }
    arrive(&db, &world, system, id, true).await.unwrap();
    let (npc, remaining) = world.with(system, move |s| {
        let scene = &s.facwar_state.sites[&id];
        assert!(!scene.npcs.is_empty());
        (scene.npcs[0].0, scene.row.npc_remaining)
    }).await.unwrap();
    assert_physical_isolation(&world, system).await;
    let (center, defender) = world.with(system, move |s| {
        let scene = &s.facwar_state.sites[&id]; (scene.center, scene.row.owner_id)
    }).await.unwrap();
    let pilot = install_player(&db, &world, system, center, 638, None).await;
    let character = pilot.character;
    let attacker = world.sde().facwar.warzone(system).unwrap().factions.into_iter().find(|faction| *faction != defender).unwrap();
    for (faction, expected) in [(None, false), (Some(defender), false), (Some(attacker), true)] {
        world.with(system, move |s| s.refresh_character_war_faction(character, faction)).await.unwrap();
        assert!(world.after(system, 15_000).await);
        assert_eq!(world.with(system, move |s| s.npc_has_target(npc)).await.unwrap(), expected,
            "defending NPCs acquire only the exact local enemy militia");
    }
    crate::services::tests::fixture::cleanup_ship(&db, Some(&world), pilot).await.unwrap();
    world.remove_ball(system, npc).await;
    let remaining_after = world.with(system, move |s| s.facwar_state.sites[&id].row.npc_remaining).await.unwrap();
    assert_eq!(remaining_after, remaining, "unload or recovery is not a committed death");
    assert!(rows::get(&db, id).await.unwrap().unwrap().terminal.is_none());
}

#[cfg(feature = "tests-combat")]
async fn assert_physical_isolation(world: &Arc<World>, system: i64) {
    let definitions = policy(None).unwrap();
    let sites: Vec<_> = system_sites(system).into_iter().filter(owns).collect();
    let clearance = definitions.layout.celestial_clearance_m as f64;
    for (index, site) in sites.iter().enumerate() {
        let inner = landing_position(site, true).unwrap();
        for celestial in world.sde().map.celestials(system) {
            let position = [celestial.x.unwrap_or(0.0), celestial.y.unwrap_or(0.0), celestial.z.unwrap_or(0.0)];
            assert!(dist(site.pos, position) >= clearance);
            assert!(dist(inner, position) >= clearance);
        }
        for station in world.sde().map.stations().filter(|station| station.solar_system_id == Some(system)) {
            let position = [station.x.unwrap_or(0.0), station.y.unwrap_or(0.0), station.z.unwrap_or(0.0)];
            assert!(dist(site.pos, position) >= clearance && dist(inner, position) >= clearance);
        }
        for other in sites.iter().skip(index + 1) {
            assert!(dist(site.pos, other.pos) >= clearance);
            assert!(dist(inner, landing_position(other, true).unwrap()) >= clearance);
        }
    }
    assert!(world.with(system, |s| s.facwar_loaded()).await.unwrap());
}

async fn install_player(db: &Db, world: &Arc<World>, system: i64, position: V3, type_id: i32, faction: Option<i64>)
    -> crate::services::tests::fixture::ShipFixture {
    let player = crate::services::tests::fixture::create_ship(db, type_id,
        crate::services::tests::fixture::ShipLocation::Space { system }, &[]).await.unwrap();
    reinstall_player(db, world, system, position, type_id, &player, faction).await;
    player
}

async fn reinstall_player(db: &Db, world: &Arc<World>, system: i64, position: V3, type_id: i32,
    player: &crate::services::tests::fixture::ShipFixture, faction: Option<i64>) {
    let character = player.character;
    let body = infinity_storage::dao::items::space_ships::FreeShip {
        item_id: player.ship, type_id, owner_id: character, corporation_id: 1, alliance_id: -1, pos: position,
    };
    let prepared = crate::services::ship::balls::piloted(db, world.sde().clone(), &body, character, 0.0).await.unwrap();
    world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
    crate::services::tests::fixture::bind_cold(world, system, type_id, &[(character, player.ship)]).await;
    world.with(system, move |s| s.refresh_character_war_faction(character, faction)).await.unwrap();
}

async fn evolve(world: &Arc<World>, system: i64, seconds: i64) {
    world.with(system, move |s| {
        let target = s.current_time() + seconds;
        while s.current_time() < target {
            s.tick(s.now_ms() + infinity_core::time::MILLISECONDS_PER_SECOND);
        }
    }).await.unwrap();
}

async fn keeper(client: &mut Client, gate: i64) -> CallResult {
    let args = [Value::Int(gate)];
    let call = infinity_service::call::Call { request: None, service: "keeper", method: "ActivateAccelerationGate",
        args: &args, kwargs: &Value::None, bound: false, bind_params: None };
    let result = super::super::dungeons::gates::dispatch(client, &call).await.unwrap();
    crate::services::tests::capture_call(&call, &result);
    result
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL, imported SDE and external flock; run in its own process"]
async fn keeper_arrival_committed_defenders_and_signed_actor_capture_settle_once_after_cold_load() {
    let (db, world, system) = scene_fixture().await;
    let definitions = policy(None).unwrap();
    let site = system_sites(system).into_iter().find(|site| site.dungeon_id.and_then(|id| definitions.site(id))
        .is_some_and(|definition| definition.tier == crate::lua::content::fw_complexes::Tier::Small)).unwrap();
    let site_id = site.id;
    let (gate, gate_position, center, defender_faction) = world.with(system, move |s| {
        let scene = &s.facwar_state.sites[&site_id];
        let gate = scene.gate.unwrap();
        (gate, s.sample_position(gate).unwrap(), scene.center, scene.row.owner_id)
    }).await.unwrap();
    let attacker_faction = world.sde().facwar.warzone(system).unwrap().factions.into_iter().find(|faction| *faction != defender_faction).unwrap();
    let (mut client, peer) = crate::services::tests::client(db.clone(), 0).await;
    client.world = world.clone();
    client.sde = world.sde().clone();
    let oversized = install_player(&db, &world, system, gate_position, 638, Some(attacker_faction)).await;
    client.session.apply(vec![("charid", Value::Int(oversized.character)), ("shipid", Value::Int(oversized.ship)),
        ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system)), ("stationid", Value::None)]);
    assert!(keeper(&mut client, gate).await.is_err(), "Small gate refuses a real battleship");
    crate::services::tests::fixture::cleanup_ship(&db, Some(&world), oversized).await.unwrap();
    let attacker = install_player(&db, &world, system, gate_position, 587, Some(attacker_faction)).await;
    let attacker_character = attacker.character;
    client.session.apply(vec![("charid", Value::Int(attacker_character)), ("shipid", Value::Int(attacker.ship))]);
    let (notification_tx, mut notifications) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(attacker_character, notification_tx);
    keeper(&mut client, gate).await.unwrap();
    let mut arrived = false;
    for _ in 0..60 {
        if world.with(system, move |s| !s.facwar_state.sites[&site_id].npcs.is_empty()).await.unwrap() { arrived = true; break; }
        assert!(world.after(system, 1_000).await);
    }
    assert!(arrived, "only real warp exit activates the defenders");
    let npcs = world.with(system, move |s| s.facwar_state.sites[&site_id].npcs.iter().map(|(id, _)| *id).collect::<Vec<_>>()).await.unwrap();
    for npc in npcs {
        let hit = crate::services::combat::damage::tests::hit(&world, &db, system, npc, attacker.ship, [1e30; 4], false).await.unwrap();
        assert!(hit.lethal, "defenders must complete their actual death transaction");
    }
    assert_eq!(world.with(system, move |s| s.facwar_state.sites[&site_id].row.npc_remaining).await.unwrap(), 0);
    evolve(&world, system, 60).await;
    let offense = world.with(system, move |s| s.facwar_state.sites[&site_id].row.progress_ms).await.unwrap();
    assert!(offense > 0);
    let defender = install_player(&db, &world, system, center, 587, Some(defender_faction)).await;
    evolve(&world, system, 30).await;
    assert_eq!(world.with(system, move |s| s.facwar_state.sites[&site_id].row.progress_ms).await.unwrap(), offense, "both militias freeze one clock");
    world.remove_ball(system, attacker.ship).await;
    evolve(&world, system, 120).await;
    assert!(world.with(system, move |s| s.facwar_state.sites[&site_id].row.progress_ms < 0).await.unwrap(),
        "defense erases offense before building defensive progress");
    world.remove_ball(system, defender.ship).await;
    reinstall_player(&db, &world, system, center, 587, &attacker, Some(attacker_faction)).await;
    let issuer = world.sde().facwar.militia_corporation(attacker_faction).unwrap();
    let before_lp = infinity_storage::dao::wallets::loyalty::balance(&db, attacker_character, issuer).await.unwrap().unwrap_or(0);
    let before_vp = infinity_storage::dao::facwar::systems::get(&db, system).await.unwrap().unwrap().vp_score;
    let duration = definitions.site(site.dungeon_id.unwrap()).unwrap().duration_seconds;
    evolve(&world, system, duration + 120).await;
    // Deferred jobs run concurrently. Wait for this site's committed removal.
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while let Some((finishing, progress, remaining)) = world.with(system, move |s| {
            s.facwar_state.sites.get(&site_id).map(|scene| (scene.finishing, scene.row.progress_ms, scene.row.npc_remaining))
        }).await.unwrap() {
            assert!(finishing, "capture not queued: progress={progress} remaining={remaining}");
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    }).await.expect("completion did not remove site");
    let terminal = rows::get(&db, site_id).await.unwrap().unwrap();
    assert_eq!(terminal.terminal, Some(rows::Terminal::Captured));
    let paid = infinity_storage::dao::wallets::loyalty::balance(&db, attacker_character, issuer).await.unwrap().unwrap_or(0);
    let scored = infinity_storage::dao::facwar::systems::get(&db, system).await.unwrap().unwrap().vp_score;
    assert!(paid > before_lp && scored > before_vp);
    while let Ok((event, args)) = notifications.try_recv() {
        if matches!(event.as_str(), "OnFacWarDungeonCompleted" | "OnVictoryPointStateUpdated"
            | "OnWarzoneOccupationStateUpdated" | "OnFacWarBunkerVulnerable" | "OnFacWarBunkerNonVulnerable") {
            crate::services::tests::capture_notice(&event, &args);
        }
    }
    for (service, method) in [
        ("fwVictoryPointMgr", "GetLocalVictoryPointState"),
        ("fwWarzoneSolarsystem", "GetAllWarzonesOccupationStates"),
    ] {
        let call = infinity_service::call::Call { request: None, service, method,
            args: &[], kwargs: &Value::None, bound: false, bind_params: None };
        let result = crate::services::dispatch(&mut client, &call).await;
        crate::services::tests::capture_call(&call, &result);
        let _reply = result.unwrap();
    }
    world.remove_ball(system, attacker.ship).await;
    for character in [attacker.character, defender.character] { world.unregister_pilot_generation(character, None); }
    drop((client, peer));
    // Apply the queued departures on the accelerated clock before testing idle stop.
    evolve(&world, system, 1).await;
    world.flush_positions().await.unwrap();
    let mut unloaded = false;
    for _ in 0..200 {
        world.unload_idle_systems().await.unwrap();
        if world.with(system, |_| ()).await.is_none() { unloaded = true; break; }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }
    if !unloaded {
        let blocked = world.with(system, |s| s.unload_blocked()).await;
        panic!("completed FW timers must not pin an empty system: {blocked:?}");
    }
    world.system(system).await.unwrap();
    ensure_loaded(&db, &world, system).await.unwrap();
    ensure_loaded(&db, &world, system).await.unwrap();
    assert!(!world.with(system, move |s| s.facwar_has_site(site_id)).await.unwrap());
    assert_eq!(infinity_storage::dao::wallets::loyalty::balance(&db, attacker_character, issuer).await.unwrap().unwrap_or(0), paid);
    assert_eq!(infinity_storage::dao::facwar::systems::get(&db, system).await.unwrap().unwrap().vp_score, scored);
    crate::services::tests::fixture::cleanup_ship(&db, Some(&world), attacker).await.unwrap();
    crate::services::tests::fixture::cleanup_ship(&db, Some(&world), defender).await.unwrap();
}
