//! Real militia terminal transactions shared by the project consumer scenarios.
//! The space suite owns range, NPC and timer simulation; these scenarios exercise
//! the actual guarded terminal, journal, prepared delivery and reward authorities.
use super::*;
use crate::{db::outbox::{Outbox, SourceKey}, services::facwar::complexes};
use infinity_service::{call::CallError, facts::{FactContext, FactOrigin}};
use infinity_storage::dao::facwar::complexes::Site;

pub(super) async fn site(scene: &Scene, at: i64) -> Site {
    let sde = scene.gateway.world.sde().clone();
    crate::services::facwar::seed(&scene.db, &sde).await.unwrap();
    let pin = crate::lua::content_policy("fw_complexes").unwrap();
    let definitions = pin.fw_complexes().unwrap().clone();
    let _market = infinity_economy::market::lock().await;
    scene.db.transaction::<_, _, CallError, Outbox, _, _, _>(|tx, _| {
        let sde = sde.clone(); let definitions = definitions.clone();
        Box::pin(async move {
            for system in sde.facwar.warzones().flat_map(|zone| zone.systems.iter()).copied() {
                let sites = complexes::ensure_in(tx, &sde, &definitions, system, at).await?;
                if let Some(site) = sites.into_iter().find(|site| site.terminal.is_none()) { return Ok(site); }
            }
            panic!("an available real militia site");
        })
    }, |site, _| std::future::ready(Ok(site))).await.unwrap()
}

pub(super) async fn complete(scene: &Scene, site: &Site, pilot: usize, defending: bool, at: i64) -> crate::progress::EventEnvelope {
    let sde = scene.gateway.world.sde().clone();
    let pin = crate::lua::content_policy("fw_complexes").unwrap();
    let definitions = pin.fw_complexes().unwrap().clone();
    let definition = definitions.site(site.dungeon_id).unwrap();
    let faction = if defending { site.owner_id } else {
        *sde.facwar.warzone(site.system_id).unwrap().factions.iter().find(|&&faction| faction != site.owner_id).unwrap()
    };
    let hull = sde.types.iter().filter(|kind| kind.published == Some(true)
        && kind.category_id == Some(infinity_core::consts::CATEGORY_SHIP)
        && kind.group_id != Some(infinity_core::consts::GROUP_CAPSULE)
        && definition.allowed_ships_list.is_none_or(|list| sde.typelists.contains(i64::from(list), kind.type_id, kind.group_id, kind.category_id)))
        .min_by_key(|kind| kind.type_id).expect("legal authored site hull");
    let character = scene.actor(pilot);
    let ship = infinity_storage::dao::items::creation::rookie_ship(&scene.db, hull.type_id, character, scene.station, infinity_core::consts::FLAG_HANGAR).await.unwrap();
    let context = FactContext { corporation_id: scene.pilots[pilot].client.session.int("corpid"), alliance_id: None,
        faction_id: Some(faction), ship_id: Some(ship), ship_type_id: Some(hull.type_id), system_id: Some(site.system_id), station_id: None, origin: FactOrigin::Natural };
    let duration = infinity_core::time::ms_from_filetime_ticks(infinity_core::time::filetime_ticks_from_seconds(definition.duration_seconds));
    let input = complexes::Completion { site_id: site.site_id, winner_faction: faction, progress_ms: if defending { -duration } else { duration },
        participants: vec![complexes::Participant { character_id: character, context }], occurred_at: at };
    {
        let _market = infinity_economy::market::lock().await;
        scene.db.transaction::<_, _, CallError, Outbox, _, _, _>(|tx, outbox| {
            let sde = sde.clone(); let definitions = definitions.clone(); let input = input.clone();
            Box::pin(async move {
                let effects = complexes::complete_in(tx, outbox, &sde, &definitions, &input).await?.expect("first natural terminal");
                assert!(complexes::complete_in(tx, outbox, &sde, &definitions, &input).await?.is_none(), "same terminal cannot issue progress or LP twice");
                Ok(effects)
            })
        }, |effects, outbox| std::future::ready(crate::db::outbox::dispatch_world(effects, outbox, &scene.gateway.world))).await.unwrap();
    }
    let kind = if defending { "FactionWarfareComplexDefended" } else { "FactionWarfareComplexCaptured" };
    let key = SourceKey::canonical(kind, format!("{}:{character}", site.site_id), 0);
    let envelope = crate::dao::progress::source(&scene.db, "business", key.as_str()).await.unwrap().unwrap();
    assert_eq!((envelope.kind.as_str(), envelope.subject_character_id, envelope.origin.as_str()), (kind, Some(character), "natural"));
    envelope
}

pub(super) async fn request(scene: &Scene, request: &DynamicMessage, pilot: usize, at: i64) -> DynamicMessage {
    let pilot = &scene.pilots[pilot];
    let reply = crate::gateway::corporation_projects::tests::send_at(&scene.gateway, request, pilot.ids.account, pilot.ids.character, pilot.application, at).await;
    assert_eq!((reply.status_code, reply.status_message.as_str()), (200, ""));
    DynamicMessage::decode(response(request).descriptor(), reply.payload.unwrap().value.as_slice()).unwrap()
}

/// Freeze only independent empty-success RPC expectations; no observed bytes
/// are converted back into an oracle. Notification frames remain raw observations.
pub(super) fn claim_records(id: &str, request: &DynamicMessage, actor: i64) -> Vec<Value> {
    let reply = response(request);
    vec![
        expected(&format!("{id}.request"), "protobuf_request", request.descriptor().full_name(),
            "authored idempotent claim after committed natural earned-right settlement", actor, &[], projection(request), json!({})),
        expected(&format!("{id}.response"), "protobuf_response", reply.descriptor().full_name(),
            "claim protocol has an empty success response, independently of earned amount", actor, &[], projection(&reply), json!({})),
    ]
}

/// Preserve the actual gateway response envelope before any assertion/decoding.
pub(super) async fn captured_claim(scene: &Scene, capture: &mut Capture, id: &str, request: &DynamicMessage, pilot: usize, at: i64) {
    let pilot = &scene.pilots[pilot];
    capture.request(&format!("{id}.request"), pilot.ids.character, request);
    let reply = crate::gateway::corporation_projects::tests::send_at(&scene.gateway, request, pilot.ids.account, pilot.ids.character, pilot.application, at).await;
    capture.response(&format!("{id}.response"), pilot.ids.character, request, &reply);
    assert_eq!((reply.status_code, reply.status_message.as_str()), (200, ""));
    assert_eq!(reply.payload.as_ref().unwrap().value, response(request).encode_to_vec());
}

/// All recipients, including listeners denied private project updates, are read.
/// These are original registered-transport bytes, not re-encoded Notice values.
pub(super) fn capture_frames(scene: &mut Scene, capture: &Capture) {
    for (pilot, stream) in scene.pilots.iter().zip(&mut scene.streams) {
        while let Ok(frame) = stream.rx.try_recv() {
            capture.received_frame(pilot.ids.character, &frame);
        }
    }
}

pub(super) fn identifier_text(message: &DynamicMessage, field: &str) -> String {
    let value = message.get_field_by_name(field).unwrap();
    let bytes = value.as_message().unwrap().get_field_by_name("uuid").unwrap().as_bytes().unwrap().to_vec();
    crate::services::projects::model::id_text(bytes.as_slice().try_into().unwrap())
}

async fn drain_daily(scene: &Scene, envelope: &crate::progress::EventEnvelope) {
    use crate::progress::{self, ApplyError, ClaimMode, ContentProgressResources, DeliveryKey, DeliveryMode, PrepareOutcome};
    let registration = crate::services::daily_goals::progress::registration();
    let DeliveryMode::Prepared(prepare) = registration.mode else { panic!("prepared daily consumer") };
    let resources = ContentProgressResources { db: scene.db.clone(), sde: scene.gateway.world.sde().clone(), world: scene.gateway.world.clone(), policies: crate::lua::retained_policies().unwrap() };
    let key = DeliveryKey { consumer_key: registration.consumer_key.into(), event_id: envelope.event_id.clone() };
    let plan = match prepare(resources.clone(), key.clone()).await.unwrap() { PrepareOutcome::Ready(plan) => plan, PrepareOutcome::AlreadyApplied => panic!("new terminal receipt") };
    scene.db.transaction::<_, _, ApplyError, Outbox, _, _, _>(|tx, outbox| {
        let plan = plan.clone(); let key = key.clone(); let sde = resources.sde.clone();
        Box::pin(async move {
            progress::apply_once_tx(tx, outbox, &sde, &registration, key, Some(plan.as_ref()), ClaimMode::Blocking).await?;
            Ok(())
        })
    }, |(), outbox| std::future::ready(crate::db::outbox::dispatch_world((), outbox, &scene.gateway.world).map_err(ApplyError::from))).await.unwrap();
    assert!(matches!(prepare(resources, key).await.unwrap(), PrepareOutcome::AlreadyApplied));
}

#[tokio::test]
#[ignore = "requires dedicated initialized SDE database, serialized Lua publication and external flock"]
async fn real_fw_daily_templates_terminal_receipts_and_evermark_claims() {
    const CHILD: &str = "INFINITY_FW_DAILY_CONSUMER_CHILD";
    if std::env::var_os(CHILD).is_none() {
        assert!(capture::child("services::projects::tests::warfare::real_fw_daily_templates_terminal_receipts_and_evermark_claims").env(CHILD,"1").status().unwrap().success());
        return;
    }
    let mut scene = Scene::warfare(false).await;
    let outcome = crate::tests::catch_scenario(async {
        use infinity_storage::dao::daily_goals::{instances, periods, rewards};
        use crate::services::daily_goals::{assignment, redeem, Resources};
        let resources = Resources::from_world(&scene.gateway.world).unwrap();
        let character = scene.actor(0); let user = scene.pilots[0].ids.account;
        let identity = infinity_service::identity::Identity::from_session(&scene.pilots[0].client.session);
        let pin = crate::lua::content_policy("daily_goals").unwrap();
        assert_eq!(pin.version(), "3");
        let now = infinity_core::time::filetime_now();
        let base = periods::bounds(&scene.db, now).await.unwrap().month_end;
        let mut captured_claims = Vec::new();
        for (key, defending) in [("fw_capture", false), ("fw_defend", true)] {
            let start = (0..366).map(|offset| base + offset * infinity_core::consts::FILETIME_DAY).find(|&start| {
                let entropy = infinity_social::daily_goals::ids::entropy(character, start, pin.version(), 0);
                crate::lua::content::daily_goals::plans::assign(&pin, &infinity_social::daily_goals::policy::AssignInput { entropy }, None).unwrap().keys.iter().any(|candidate| candidate == key)
            }).expect("a naturally assigned FW template in the authored uniform pool");
            let at = start + 1;
            let assignment = assignment::ensure_at(&resources, user, character, at, false).await.unwrap();
            let day = assignment.day.unwrap();
            assert_eq!(day.version, "3");
            let before = instances::period(&scene.db, character, "day", day.period_start).await.unwrap();
            let goal = before.iter().find(|goal| {
                let snapshot: infinity_social::daily_goals::GoalSnapshot = serde_json::from_str(&goal.definition).unwrap();
                snapshot.template.key == key
            }).unwrap();
            assert_eq!((goal.target, goal.progress), (1, 0));
            let site = site(&scene, at).await;
            let event = complete(&scene, &site, 0, defending, at).await;
            drain_daily(&scene, &event).await;
            let completed = instances::period(&scene.db, character, "day", day.period_start).await.unwrap();
            let completed = completed.iter().find(|row| row.goal_id == goal.goal_id).unwrap();
            assert_eq!(completed.progress, 1); assert!(completed.completed_at.is_some()); assert!(!completed.paid);
            assert_eq!(completed.definition, goal.definition);
            let balance = infinity_social::standings::lp_balance(&scene.db, character, infinity_core::consts::CORP_HERALDRY).await.unwrap();
            redeem::redeem(&resources, &identity, user, &goal.goal_id, true, at).await.unwrap();
            redeem::redeem(&resources, &identity, user, &goal.goal_id, true, at).await.unwrap();
            assert_eq!(infinity_social::standings::lp_balance(&scene.db, character, infinity_core::consts::CORP_HERALDRY).await.unwrap(), balance + 500);
            let assets = rewards::list(&scene.db, character, &goal.goal_id, false).await.unwrap();
            assert_eq!(assets.len(), 1); assert!(assets[0].claimed_at.is_some());
            let retained = assignment::ensure_at(&resources, user, character, at, false).await.unwrap().day.unwrap();
            assert_eq!((retained.version, retained.period_start), (day.version, day.period_start));
            let mut claim = named("eve_public.dailygoal.api.RedeemRequest");
            identifier(&mut claim, "goal", &crate::services::projects::model::uuid(&goal.goal_id).unwrap());
            put(&mut claim, "redeem_current_location", P::Bool(true));
            captured_claims.push((format!("daily-{key}"), claim, at));
        }
        let settled_balance = infinity_social::standings::lp_balance(&scene.db, character, infinity_core::consts::CORP_HERALDRY).await.unwrap();
        let records = captured_claims.iter().flat_map(|(id, request, _)| claim_records(id, request, character)).collect();
        let mut capture = Capture::freeze("fw-daily", "natural FW terminals, real prepared drain and actual evermark claims; gateway replay responses and unmodified notification frames", records);
        capture_frames(&mut scene, &capture);
        for (id, request, at) in captured_claims {
            captured_claim(&scene, &mut capture, &id, &request, 0, at).await;
            capture_frames(&mut scene, &capture);
        }
        assert_eq!(infinity_social::standings::lp_balance(&scene.db, character, infinity_core::consts::CORP_HERALDRY).await.unwrap(), settled_balance);
        capture.finish();
        eprintln!("FW_DAILY_GATEWAY_CAPTURE_COMPLETE");
    }).await;
    let character = scene.actor(0);
    for sql in [
        "DELETE FROM game.daily_goal_payments WHERE character_id=$1",
        "DELETE FROM game.daily_goal_rewards WHERE goal_id IN (SELECT goal_id FROM game.daily_goal_instances WHERE character_id=$1)",
        "DELETE FROM game.daily_goal_instances WHERE character_id=$1",
        "DELETE FROM game.daily_goal_periods WHERE character_id=$1",
    ] {
        scene.db.execute(sql, &[&character]).await.unwrap();
    }
    scene.cleanup().await;
    if let Err(error) = outcome { std::panic::resume_unwind(error); }
}
