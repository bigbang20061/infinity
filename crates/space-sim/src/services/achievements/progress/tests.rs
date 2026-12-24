//! Real complex settlement reaches the normal achievement receipt consumer.
//! Uses the unchanged ACHV catalogue, startup policy, taxed LP transaction and
//! player ship fixture; no synthetic warfare events or retained packages.
use super::*;
use std::sync::Arc;
use crate::{progress::{self, ApplyOutcome, ClaimMode, DeliveryKey, Registry}, services::{facwar::{self, complexes}, tests::fixture}};
use infinity_core::{consts::{CATEGORY_SHIP, GROUP_FRIGATE}, time::{filetime_now, filetime_ticks_from_seconds, ms_from_filetime_ticks}};
use infinity_service::facts::{FactContext, FactOrigin};
use infinity_storage::dao::facwar::{complexes as sites, systems};

#[tokio::test]
#[ignore = "requires dedicated initialized SDE database and CONFIG; run exact in a fresh process"]
async fn natural_capture_advances_achievement_once_and_rejects_administrative_completion() {
    let config = infinity_config::Config::load(progress::mining_record_size()).unwrap();
    crate::tests::init_config_with(config.game_config());
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let registry = Registry::new(vec![], vec![registration()]).unwrap();
    let registry = progress::tests::fixture_registry(&db, registry).await;
    let db = db.with_progress_registry(registry);
    let world = crate::space::World::new(db.clone(), sde.clone(), 1);
    fixture::start_content_host(&config, &db, &sde, &world).await;
    facwar::seed(&db, &sde).await.unwrap();
    let policy = crate::lua::content_policy("fw_complexes").unwrap();
    let definitions = policy.fw_complexes().unwrap().clone();
    // Use a previously unmaterialized system so teardown owns every created site.
    let mut selected = None;
    for zone in sde.facwar.warzones() {
        for &system in &zone.systems {
            if sites::load(&db, system).await.unwrap().is_empty() {
                let before = systems::get(&db, system).await.unwrap().unwrap();
                if let Some(winner) = zone.factions.iter().copied().find(|&id| id != before.occupier_id) {
                    selected = Some((before, winner));
                    break;
                }
            }
        }
        if selected.is_some() { break; }
    }
    let (before, winner) = selected.expect("unmaterialized empire warzone system");
    let system = before.system_id;
    let ship_type = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SHIP)
        && ty.group_id == Some(GROUP_FRIGATE) && ty.published == Some(true)).unwrap().type_id;
    let pilot = fixture::create_ship(&db, ship_type, fixture::ShipLocation::Space { system }, &[]).await.unwrap();
    let character = pilot.character;
    let (sender, _receiver) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(character, sender);
    world.set_online_session(character, Some(infinity_core::session::OnlineSession {
        corp_account_key: None, character_id: character, user_id: Some(pilot.account),
        session_id: character, ship_id: Some(pilot.ship), station_id: None,
        system_id: Some(system), corporation_id: None, alliance_id: None,
        faction_id: Some(winner), fleet_id: None, role: 0, corporation_role: 0,
    }));
    let mut notices = crate::gateway::tests::notice_stream(&world, [31; infinity_core::consts::UUID_LEN], character, 128);
    let now = filetime_now();
    let context = FactContext { corporation_id: None, alliance_id: None, faction_id: Some(winner),
        ship_id: Some(pilot.ship), ship_type_id: Some(ship_type), system_id: Some(system), station_id: None,
        origin: FactOrigin::Natural };
    let _economy = infinity_economy::market::lock().await;
    let generated = db.transaction(|tx, _: &mut ()| {
        let definitions = definitions.clone(); let sde = sde.clone();
        Box::pin(async move { complexes::ensure_in(tx, &sde, &definitions, system, now).await })
    }, |value, ()| async move { Ok(value) }).await.unwrap();
    let site = generated.first().unwrap();
    let definition = definitions.site(site.dungeon_id).unwrap();
    let archetype = definition.archetype;
    let input = complexes::Completion { site_id: site.site_id, winner_faction: winner,
        progress_ms: ms_from_filetime_ticks(filetime_ticks_from_seconds(definition.duration_seconds)),
        participants: vec![complexes::Participant { character_id: character, context }], occurred_at: now };
    let achievement = infinity_content::uuid_text::parse("8ec7f0f6-c251-5e6d-b303-241e80aabee1", infinity_content::uuid_text::Case::Either).unwrap();
    assert!(matches!(super::super::queries::get_achievement(&db, &sde, character, achievement).await.unwrap().progress,
        super::super::Progress::Cumulative(0)));
    let mut administrative = input.clone();
    administrative.participants[0].context.origin = FactOrigin::Gm;
    let refused = db.transaction(|tx, outbox: &mut Outbox| {
        let input = administrative.clone(); let definitions = definitions.clone(); let sde = sde.clone();
        Box::pin(async move { complexes::complete_in(tx, outbox, &sde, &definitions, &input).await })
    }, |value, outbox| std::future::ready(crate::db::outbox::dispatch_world(value, outbox, &world))).await;
    assert!(refused.is_err());
    assert!(notices.rx.try_recv().is_err(), "refused administrative completion has no achievement notice");
    let effects = db.transaction(|tx, outbox: &mut Outbox| {
        let input = input.clone(); let definitions = definitions.clone(); let sde = sde.clone();
        Box::pin(async move { complexes::complete_in(tx, outbox, &sde, &definitions, &input).await })
    }, |value, outbox| std::future::ready(crate::db::outbox::dispatch_world(value, outbox, &world))).await.unwrap().unwrap();
    complexes::publish(&world, effects);
    let replay = db.transaction(|tx, outbox: &mut Outbox| {
        let input = input.clone(); let definitions = definitions.clone(); let sde = sde.clone();
        Box::pin(async move { complexes::complete_in(tx, outbox, &sde, &definitions, &input).await })
    }, |value, outbox| std::future::ready(crate::db::outbox::dispatch_world(value, outbox, &world))).await.unwrap();
    assert!(replay.is_none());
    let rows = db.query("SELECT event_id::text AS event_id FROM game.progress_events WHERE subject_character_id=$1 AND kind='FactionWarfareComplexCaptured'", &[&character]).await.unwrap();
    assert_eq!(rows.len(), 1);
    let key = DeliveryKey { consumer_key: registration().consumer_key.into(), event_id: rows[0].get("event_id") };
    for replay in [false, true] {
        let result = db.transaction(|tx, outbox: &mut Outbox| {
            let key = key.clone(); let sde = sde.clone();
            Box::pin(async move {
                if !replay {
                    let crate::dao::progress::DeliveryState::Pending(mut envelope) = crate::dao::progress::lock_delivery(tx, &key).await? else { panic!("pending capture receipt"); };
                    let facts = source::normalize(&envelope, &sde).unwrap();
                    assert_eq!(facts.len(), 1);
                    assert!(facts[0].fact.parameters.iter().any(|p| p.key == "location" && p.values.iter().any(|v| v.value_type == "solarsystem" && v.value == system.to_string())));
                    assert!(facts[0].fact.parameters.iter().any(|p| p.key == "fw_complex_type" && p.values.iter().any(|v| v.value_type == "archetype" && v.value == archetype.to_string())));
                    envelope.source_key.push_str(":wrong-character");
                    assert!(source::normalize(&envelope, &sde).is_err());
                    envelope.origin = "gm".into();
                    assert!(source::normalize(&envelope, &sde).unwrap().is_empty());
                }
                progress::apply_once_tx(tx, outbox, &sde, &registration(), key, None, ClaimMode::Blocking).await
            })
        }, |value, outbox| std::future::ready(crate::db::outbox::dispatch_world(value, outbox, &world).map_err(ApplyError::Call))).await.unwrap();
        assert!(if replay { matches!(result, ApplyOutcome::AlreadyApplied) } else { matches!(result, ApplyOutcome::Applied) });
        let mut captured = 0;
        while let Ok(frame) = notices.rx.try_recv() {
            let (_, payload) = crate::gateway::tests::decode_notice(&frame);
            use prost_reflect::ReflectMessage;
            assert!(payload.descriptor().full_name().starts_with("eve_public.achievement."));
            assert!(!replay, "replayed receipt must not republish achievement notices");
            crate::gateway::tests::capture_achievement(serde_json::json!({
                "id": format!("fw-capture-natural-{captured}"),
                "kind": "notice",
                "bytes": infinity_core::hash::hex_bytes(&frame),
                "recipient_application": infinity_core::hash::hex_bytes(&[31; infinity_core::consts::UUID_LEN]),
                "recipient_character": character
            }));
            captured += 1;
        }
        if !replay { assert!(captured > 0, "natural capture receipt publishes achievement progress"); }
        assert!(matches!(super::super::queries::get_achievement(&db, &sde, character, achievement).await.unwrap().progress,
            super::super::Progress::Cumulative(1)));
    }
    let after = systems::get(&db, system).await.unwrap().unwrap();
    facwar::operations::update(&db, &world, &after, before).await.unwrap();
    let ids: Vec<_> = generated.iter().map(|site| site.site_id).collect();
    db.execute("DELETE FROM game.fw_complexes WHERE site_id=ANY($1)", &[&ids]).await.unwrap();
    fixture::cleanup_ship(&db, None, pilot).await.unwrap();
}
