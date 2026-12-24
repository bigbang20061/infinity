//! Player reward conservation, terminal idempotency and infrastructure capture.
//! Uses production retained policy and real transactions; the scenario rolls back
//! its warzone changes so it cannot consume another test's persistent sites.
use super::*;
use crate::{db::Db, services::tests::{self as service_tests, fixture}};
use infinity_storage::dao::wallets::loyalty;

/// These isolated scenarios deliberately roll back their terminals. Capture only
/// responses actually returned by the subsequent committed-state reads; there is
/// no post-commit actor publication here and thus no terminal notification frame.
async fn capture_restored_state(client: &mut crate::client::Client) {
    if std::env::var("INFINITY_FW_NATIVE_CAPTURE").as_deref() != Ok("1") { return; }
    let kwargs = marshal::Value::Dict(vec![]);
    for (service, method) in [
        ("fwVictoryPointMgr", "GetAllVictoryPointStates"),
        ("fwWarzoneSolarsystem", "GetAllWarzonesOccupationStatesUncached"),
    ] {
        let request = infinity_service::call::Call {
            request: None, service, method, args: &[], kwargs: &kwargs,
            bound: false, bind_params: None,
        };
        let actual = crate::services::dispatch(client, &request).await;
        service_tests::capture_call(&request, &actual);
        actual.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL, imported SDE and external flock"]
async fn completed_site_splits_actual_vp_and_taxed_lp_once() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let (mut client, peer) = service_tests::client(db.clone(), 0).await;
    let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    fixture::start_content_host(&config, &db, &client.sde, &client.world).await;
    let policy = crate::lua::content_policy("fw_complexes").unwrap();
    let definitions = policy.fw_complexes().unwrap().clone();
    let sde = client.sde.clone();
    super::super::seed(&db, &sde).await.unwrap();
    let first = fixture::create(&db).await.unwrap();
    let second = fixture::create(&db).await.unwrap();
    let station = sde.map.stations().next().unwrap().station_id;
    let corporation = fixture::create_corporation(&db, first.character, station).await.unwrap();
    fixture::assign_corporation(&db, first.character, corporation, 0).await.unwrap();
    fixture::assign_corporation(&db, second.character, corporation, 0).await.unwrap();
    db.execute("UPDATE game.corporations SET lp_tax_rate=0.1 WHERE corporation_id=$1", &[&corporation]).await.unwrap();
    let now = infinity_core::time::filetime_now();
    let _economy = infinity_economy::market::lock().await;
    let result: Result<(), CallError> = db.transaction(|tx, outbox: &mut Outbox<()>| {
        let sde = sde.clone(); let definitions = definitions.clone();
        Box::pin(async move {
            let zone = sde.facwar.warzones().next().unwrap();
            let system_id = zone.systems.iter().copied().find(|&system| sde.map.jumps(system).iter().any(|id| zone.systems.contains(id))).unwrap();
            let original = lock_system(tx, &sde, system_id).await?;
            let mut prepared = original.clone();
            prepared.occupier_id = zone.factions[0];
            // Saturation makes the actual moved VP smaller than the site's nominal VP.
            prepared.vp_score = definitions.vulnerability_vp - 1;
            operations::update_in(tx, &sde, &original, prepared.clone()).await?;
            // A hostile neighboring occupation creates a genuine frontline with
            // multiple quota slots, rather than substituting a synthetic policy.
            let neighbor_id = *sde.map.jumps(system_id).iter().find(|id| zone.systems.contains(id)).unwrap();
            let neighbor = systems::get(tx, neighbor_id).await.map_err(db_err)?.unwrap();
            let mut hostile_neighbor = neighbor.clone();
            hostile_neighbor.occupier_id = zone.factions[1];
            operations::update_in(tx, &sde, &neighbor, hostile_neighbor).await?;
            let sites = ensure_in(tx, &sde, &definitions, system_id, now).await?;
            let site = &sites[0];
            let winner = zone.factions[1];
            let issuer = sde.facwar.militia_corporation(winner).unwrap();
            let definition = definitions.site(site.dungeon_id).unwrap();
            let distribution = definitions.distribution(adjacency(tx, &sde, system_id).await?);
            let gross = definitions.lp_pool(definition, distribution, false, prepared.vp_score);
            let mut characters = [first.character, second.character]; characters.sort_unstable();
            let before = loyalty::balance(tx, corporation, issuer).await.map_err(db_err)?.unwrap_or(0);
            let mut personal_before = Vec::new();
            for &character in &characters { personal_before.push(loyalty::balance(tx, character, issuer).await.map_err(db_err)?.unwrap_or(0)); }
            let mut participants = Vec::new();
            for &character_id in &characters {
                let ship = infinity_storage::dao::items::creation::positioned(tx, 587, character_id, system_id, [0.0; 3]).await.map_err(db_err)?;
                participants.push(Participant { character_id, context: FactContext {
                    corporation_id: Some(corporation), alliance_id: None, faction_id: Some(winner), ship_id: Some(ship),
                    ship_type_id: Some(587), system_id: Some(system_id), station_id: None, origin: FactOrigin::Natural,
                }});
            }
            let input = Completion { site_id: site.site_id, winner_faction: winner,
                progress_ms: ms_from_filetime_ticks(filetime_ticks_from_seconds(definition.duration_seconds)), participants, occurred_at: now };
            assert!(complete_in(tx, outbox, &sde, &definitions, &input).await?.is_some());
            assert!(complete_in(tx, outbox, &sde, &definitions, &input).await?.is_none());
            let mut net = 0;
            for (index, &character) in characters.iter().enumerate() {
                let received = loyalty::balance(tx, character, issuer).await.map_err(db_err)?.unwrap_or(0) - personal_before[index];
                assert_eq!(received, share(gross, characters.len(), index) - share(gross, characters.len(), index) / 10);
                net += received;
                let stats = statistics::read(tx, statistics::CHARACTER, character, now).await.map_err(db_err)?;
                assert_eq!(stats.vp_total, i64::from(index == 0));
            }
            let tax = loyalty::balance(tx, corporation, issuer).await.map_err(db_err)?.unwrap_or(0) - before;
            assert_eq!(gross, net + tax);
            assert_eq!(statistics::read(tx, statistics::CORPORATION, corporation, now).await.map_err(db_err)?.vp_total, 1);
            assert_eq!(systems::get(tx, system_id).await.map_err(db_err)?.unwrap().vp_score, definitions.vulnerability_vp);
            // Two actual completions retain independent replacement deadlines.
            let later_site = &sites[1];
            let mut later = input.clone();
            later.site_id = later_site.site_id;
            later.occurred_at = now + filetime_ticks_from_seconds(60);
            later.progress_ms = ms_from_filetime_ticks(filetime_ticks_from_seconds(definitions.site(later_site.dungeon_id).unwrap().duration_seconds));
            let second_effects = complete_in(tx, outbox, &sde, &definitions, &later).await?.unwrap();
            let first_due = now + filetime_ticks_from_seconds(site.respawn_seconds);
            let first_replacement = ensure_in(tx, &sde, &definitions, system_id, first_due).await?;
            assert!(first_replacement.iter().any(|row| row.slot == site.slot && row.site_id != site.site_id));
            assert!(!first_replacement.iter().any(|row| row.slot == later_site.slot));
            assert!(dao::get(tx, later_site.site_id).await.map_err(db_err)?.unwrap().terminal.is_some());
            let second_replacement = ensure_in(tx, &sde, &definitions, system_id, second_effects.respawn_at).await?;
            assert!(second_replacement.iter().any(|row| row.slot == later_site.slot && row.site_id != later_site.site_id));
            // A real rejected outer operation must roll the terminal, money, VP and facts back together.
            Err(CallError::Internal(anyhow::anyhow!("rollback isolated warzone scenario")))
        })
    }, |(), _| async { Ok(()) }).await;
    assert!(matches!(&result, Err(CallError::Internal(error)) if error.to_string() == "rollback isolated warzone scenario"), "{result:?}");
    for character in [first.character, second.character] {
        assert!(crate::db::outbox::tests::events(&db, "FactionWarfareComplexCaptured", character).await.is_empty());
        assert!(crate::db::outbox::tests::events(&db, "LoyaltyPointsEarned", character).await.is_empty());
    }
    capture_restored_state(&mut client).await;
    fixture::cleanup_corporation(&db, corporation, &[first.character, second.character], 0).await.unwrap();
    fixture::cleanup(&db, first).await.unwrap();
    fixture::cleanup(&db, second).await.unwrap();
    drop((client, peer));
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL, imported SDE and external flock"]
async fn vulnerable_hub_requires_enemy_and_one_percent_then_rebuilds_quota() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let (mut client, peer) = service_tests::client(db.clone(), 0).await;
    let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    fixture::start_content_host(&config, &db, &client.sde, &client.world).await;
    let policy = crate::lua::content_policy("fw_complexes").unwrap();
    let definitions = policy.fw_complexes().unwrap().clone();
    let sde = client.sde.clone();
    super::super::seed(&db, &sde).await.unwrap();
    let now = infinity_core::time::filetime_now();
    let result: Result<(), CallError> = db.transaction(|tx, _: &mut Outbox<()>| {
        let definitions = definitions.clone(); let sde = sde.clone();
        Box::pin(async move {
            let zone = sde.facwar.warzones().next().unwrap();
            let system_id = zone.systems[0];
            let original = lock_system(tx, &sde, system_id).await?;
            let mut vulnerable = original.clone(); vulnerable.occupier_id = zone.factions[0]; vulnerable.vp_score = definitions.vulnerability_vp;
            operations::update_in(tx, &sde, &original, vulnerable.clone()).await?;
            let hub = dao::ensure_hub(tx, system_id).await.map_err(db_err)?;
            let damaged = dao::load_hub(tx, system_id).await.map_err(db_err)?;
            assert!(dao::checkpoint_hub(tx, hub, damaged.generation, [0.0, 0.0, 0.02]).await.map_err(db_err)?);
            assert_eq!(dao::load_hub(tx, system_id).await.map_err(db_err)?.health, [0.0, 0.0, 0.02]);
            let old = ensure_in(tx, &sde, &definitions, system_id, now).await?;
            let mut hit = HubCapture { system_id, expected_owner: vulnerable.occupier_id, attacker_faction: zone.factions[1], remaining_hull_fraction: 0.02, occurred_at: now };
            assert!(flip_in(tx, &sde, &definitions, &hit).await?.is_none());
            hit.remaining_hull_fraction = 0.01; hit.attacker_faction = vulnerable.occupier_id;
            assert!(flip_in(tx, &sde, &definitions, &hit).await?.is_none());
            hit.attacker_faction = zone.factions[1];
            let effects = flip_in(tx, &sde, &definitions, &hit).await?.unwrap();
            assert_eq!(effects.withdrawn.len(), old.len());
            assert!(effects.sites.iter().all(|site| site.owner_id == hit.attacker_faction && site.progress_ms == 0));
            assert_eq!(dao::ensure_hub(tx, system_id).await.map_err(db_err)?, hub);
            assert_eq!(dao::load_hub(tx, system_id).await.map_err(db_err)?.health, [1.0; 3]);
            assert!(!dao::checkpoint_hub(tx, hub, damaged.generation, [0.0, 0.0, 0.02]).await.map_err(db_err)?);
            assert!(flip_in(tx, &sde, &definitions, &hit).await?.is_none());
            let after = systems::get(tx, system_id).await.map_err(db_err)?.unwrap();
            assert_eq!((after.occupier_id, after.vp_score, after.date_taken), (hit.attacker_faction, 0, Some(now)));
            Err(CallError::Internal(anyhow::anyhow!("rollback isolated hub scenario")))
        })
    }, |(), _| async { Ok(()) }).await;
    assert!(matches!(&result, Err(CallError::Internal(error)) if error.to_string() == "rollback isolated hub scenario"), "{result:?}");
    capture_restored_state(&mut client).await;
    drop((client, peer));
}
