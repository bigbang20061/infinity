//! Physical loss integration: tied natural militia credit, frozen affiliation,
//! player attribution, and administrative-origin refusal.
use super::*;
use std::sync::Arc;
use crate::{db::{Db, outbox::Outbox}, lua::events::combat::{CombatEntity, ConflictKind},
    services::{achievements, ship::loss::{self, facts, LossInput}, tests::fixture}, space::World, progress};
use infinity_core::{binary_amount::ExactBinarySum, consts::{CATEGORY_SHIP, FACTION_AMARR, FACTION_MINMATAR, TYPE_CAPSULE}};
use crate::services::effects::online::OnlineChanged;
use infinity_service::identity::Identity;
use infinity_service::facts::FactContext;
use infinity_storage::dao::{characters::selection, items::creation};
use prost_reflect::ReflectMessage;
use infinity_core::session::OnlineSession;
use crate::gateway::tests::{notice_stream, decode_notice, capture_achievement};
use infinity_core::hash::hex_bytes;

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn physical_loss_credits_all_tied_militia_players_once() { scenario(FactOrigin::Natural).await; }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn administrative_damage_cannot_produce_militia_kill_credit() { scenario(FactOrigin::Gm).await; }

async fn scenario(origin: FactOrigin) {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let registry = progress::tests::fixture_registry(
        &db, progress::Registry::new(vec![], vec![achievements::progress::registration()]).unwrap(),
    ).await;
    let db = db.with_progress_registry(registry);
    let victim = fixture::create(&db).await.unwrap();
    let first = fixture::create(&db).await.unwrap();
    let second = fixture::create(&db).await.unwrap();
    let root = std::env::temp_dir().join(format!("militia-loss-{}", victim.character));
    let world = World::new(db.clone(), sde.clone(), 1);
    fixture::start_killmark_host(&root, &db, &sde, &world).await;
    let mut losses = Vec::new();
    let result = crate::tests::catch_scenario(async {
        // Retail combat_faction_supremacy achievement identity.
        let achievement = [0xd8, 0x35, 0x6c, 0x59, 0xa0, 0xec, 0x55, 0x3b, 0x83, 0x01, 0x9d, 0x6b, 0x72, 0x36, 0x13, 0x9f];
        for owner in [first.character, second.character] {
            assert!(matches!(achievements::queries::get_achievement(&db, &sde, owner, achievement).await.unwrap().progress,
                achievements::Progress::Cumulative(0)));
        }
        // This producer must also work outside the occupation warzones.
        let system = sde.map.systems().find(|s| sde.facwar.warzone(s.solar_system_id).is_none()).unwrap().solar_system_id;
        let hull = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SHIP) && ty.type_id != TYPE_CAPSULE).unwrap().type_id;
        let ship = creation::positioned(&db, hull, victim.character, system, [0.0; 3]).await.unwrap();
        losses.push(ship);
        let home = sde.map.stations().find(|s| s.solar_system_id.is_some() && s.constellation_id.is_some() && s.region_id.is_some()).unwrap().station_id;
        db.execute("UPDATE game.characters SET solar_system_id=$2, station_id=NULL, ship_id=$3, home_station_id=$4 WHERE character_id=$1", &[&victim.character, &system, &ship, &home]).await.unwrap();
        let at = infinity_core::time::filetime_now();
        let entity = |item, type_id, character, faction| CombatEntity { item_id: item, type_id, incarnation: [1; 16],
            character_id: Some(character), corporation_id: None, alliance_id: None, faction_id: Some(faction) };
        let context = |entity: CombatEntity| FactContext { corporation_id: None, alliance_id: None, faction_id: entity.faction_id,
            ship_id: Some(entity.item_id), ship_type_id: Some(entity.type_id), system_id: Some(system), station_id: None, origin: FactOrigin::Natural };
        let target = entity(ship, hull, victim.character, FACTION_MINMATAR);
        let first_ship = creation::positioned(&db, TYPE_CAPSULE, first.character, system, [0.0; 3]).await.unwrap();
        let second_ship = creation::positioned(&db, TYPE_CAPSULE, second.character, system, [0.0; 3]).await.unwrap();
        let a = entity(first_ship, TYPE_CAPSULE, first.character, FACTION_AMARR);
        let b = entity(second_ship, TYPE_CAPSULE, second.character, FACTION_AMARR);
        let mut contributions = Vec::new();
        for (source, amount) in [(a, 2.0), (b, 2.0)] {
            let mut exact_damage = ExactBinarySum::default();
            assert!(exact_damage.try_add(amount));
            let mut historical = context(source);
            historical.origin = origin;
            contributions.push(ContributionEntry { attacker_id: source.character_id.unwrap(), source_ship_id: Some(source.item_id),
                source_ship_type: Some(source.type_id), weapon_type_id: None, damage: amount, last_damage_at: at, illegal: false,
                entity: source, exact_damage, context: historical });
        }
        let input = LossInput { position: [0.0; 3], source: Default::default(), lethal_at: at, contributions,
            victim: target, context: context(target),
            conflict: ConflictKind::PlayerVersusPlayer, pending: Arc::new(facts::PlayerLossContext::new(None, [0.0; 3])), recloner: None };
        *infinity_core::poison::lock_or_exit(input.pending.rights.lock()) = Some(infinity_storage::dao::items::loot_rights::LootRights {
            owner: first.character, corporation: None, fleet: None, abandoned: false });
        input.pending.prepare_killmarks(&input, &sde, false).unwrap();
        let identity = Identity { char_id: victim.character, corp_id: 1, ship_id: Some(ship), station_id: None, system_id: Some(system) };
        for attempt in 0..2 {
            let outcome = db.transaction(|tx, outbox: &mut Outbox<OnlineChanged>| {
                let (sde, input) = (sde.clone(), input.clone());
                Box::pin(async move {
                    let prepared = loss::prepare_player_loss(tx, &sde, &identity, &input, None, &Default::default(), outbox, None).await?;
                    let Some(prepared) = prepared else { return Ok(None); };
                    loss::destroy_ship_in_transaction(tx, outbox, &identity, &sde, &input, prepared, None, &[], &[]).await.map(|(outcome, _)| outcome)
                })
            }, |outcome, _| async move { Ok(outcome) }).await.unwrap();
            assert_eq!(outcome.is_some(), attempt == 0);
        }
        assert_ne!(selection::ship_id(&db, victim.character).await.unwrap(), Some(ship));
        assert_eq!(db.query_one("SELECT count(*) AS n FROM game.killmails WHERE victim_item_id=$1", &[&ship]).await.unwrap().get::<_, i64>("n"), 1);
        for (index, owner) in [first.character, second.character].into_iter().enumerate() {
            let label = if index == 0 { "first" } else { "second" };
            let pilot = if index == 0 { first } else { second };
            let hull = if index == 0 { a } else { b };
            let application = [31 + index as u8; infinity_core::consts::UUID_LEN];
            let (tx, _pilot_rx) = tokio::sync::mpsc::unbounded_channel();
            world.register_pilot(owner, tx);
            world.set_online_session(owner, Some(OnlineSession { corp_account_key: None,
                character_id: owner, user_id: Some(pilot.account), session_id: owner,
                ship_id: Some(hull.item_id), station_id: None, system_id: Some(system), corporation_id: None,
                alliance_id: None, faction_id: hull.faction_id, fleet_id: None, role: 0, corporation_role: 0 }));
            let mut stream = notice_stream(&world, application, owner, 32);
            let expected = i64::from(origin == FactOrigin::Natural);
            assert_eq!(statistics::read(&db, statistics::CHARACTER, owner, at).await.unwrap().kills_total, expected);
            let rows = db.query("SELECT event_id::text AS event_id,source_key,origin FROM game.progress_events WHERE kind='FactionWarfareMostDamageKill' AND subject_character_id=$1", &[&owner]).await.unwrap();
            assert_eq!(rows.len() as i64, expected);
            if expected != 0 {
                assert_eq!(rows[0].get::<_, String>("source_key"), format!("FactionWarfareMostDamageKill:{ship}:{owner}"));
                assert_eq!(rows[0].get::<_, String>("origin"), "natural");
                let key = progress::DeliveryKey { consumer_key: achievements::progress::registration().consumer_key.into(),
                    event_id: rows[0].get("event_id") };
                for replay in [false, true] {
                    let registration = achievements::progress::registration();
                    let applied = db.transaction(|tx, outbox: &mut Outbox| {
                        let (key, sde) = (key.clone(), sde.clone());
                        Box::pin(async move {
                            progress::apply_once_tx(tx, outbox, &sde, &registration, key, None, progress::ClaimMode::Blocking).await
                        })
                    }, |applied, outbox| {
                        let world = world.clone();
                        async move { crate::db::outbox::dispatch_world(applied, outbox, &world).map_err(progress::ApplyError::Call) }
                    }).await.unwrap();
                    assert!(matches!((replay, applied), (false, progress::ApplyOutcome::Applied) | (true, progress::ApplyOutcome::AlreadyApplied)));
                    let mut progressed = 0;
                    let mut frames = 0;
                    while let Ok(frame) = stream.rx.try_recv() {
                        let (_, payload) = decode_notice(&frame);
                        if payload.descriptor().full_name() == "eve_public.achievement.api.ProgressedNotice" {
                            progressed += 1;
                        }
                        capture_achievement(serde_json::json!({"id":format!("fw-kill-natural-{label}-{frames}"),
                            "kind":"notice","bytes":hex_bytes(&frame),"recipient_application":hex_bytes(&application),
                            "recipient_character":owner}));
                        frames += 1;
                    }
                    assert_eq!(progressed, usize::from(!replay));
                    if replay { assert_eq!(frames, 0, "receipt replay must not publish another notice"); }
                }
            }
            assert!(matches!(achievements::queries::get_achievement(&db, &sde, owner, achievement).await.unwrap().progress,
                achievements::Progress::Cumulative(value) if value == expected as u64));
            assert!(stream.rx.try_recv().is_err(), "administrative damage must not publish natural achievement notices");
            world.unregister_pilot_generation(owner, None);
        }
    }).await;
    for owner in [first.character, second.character] {
        db.execute("DELETE FROM game.fw_statistics WHERE owner_kind=$1 AND owner_id=$2", &[&statistics::CHARACTER, &owner]).await.unwrap();
    }
    loss::tests::cleanup(&db, victim, &losses).await;
    fixture::cleanup(&db, first).await.unwrap();
    fixture::cleanup(&db, second).await.unwrap();
    let _ = std::fs::remove_dir_all(root);
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
