//! Persisted and Lua contracts for natural faction-warfare facts.
use super::*;
use crate::{db::outbox::SourceKey, lua::events::combat::CombatEntity, progress::{codec, receipt_matches, EventEnvelope}};
use infinity_core::consts::{FACTION_CALDARI, FACTION_GALLENTE};

fn context() -> FactContext {
    FactContext { corporation_id: None, alliance_id: None, faction_id: Some(FACTION_CALDARI),
        ship_id: Some(4), ship_type_id: Some(5), system_id: Some(6), station_id: None, origin: FactOrigin::Natural }
}

fn events() -> [GameEvent; 3] {
    let attacker = CombatEntity { item_id: 4, type_id: 5, incarnation: [1; 16], character_id: Some(1),
        corporation_id: None, alliance_id: None, faction_id: Some(FACTION_CALDARI) };
    let victim = CombatEntity { item_id: 7, character_id: Some(8), faction_id: Some(FACTION_GALLENTE), ..attacker };
    [
        GameEvent::FactionWarfareComplexCaptured { char_id: 1, site_id: 2, dungeon_type: 3, archetype: 33,
            system_id: 6, previous_owner: FACTION_GALLENTE, faction: FACTION_CALDARI, occurred_at: 9, context: context() },
        GameEvent::FactionWarfareComplexDefended { char_id: 1, site_id: 2, dungeon_type: 3, archetype: 33,
            system_id: 6, owner: FACTION_CALDARI, faction: FACTION_CALDARI, occurred_at: 9, context: context() },
        GameEvent::FactionWarfareMostDamageKill { char_id: 1, loss_id: 2, killmail_id: 3,
            attacker, victim, system_id: 6, occurred_at: 9, context: context() },
    ]
}

#[test]
fn natural_facts_survive_persistence_lua_and_receipt_validation() {
    let lua = mlua::Lua::new();
    for event in events() {
        let kind = event.kind();
        assert!(crate::lua::events::known_kind(kind));
        let payload = codec::encode(&event).unwrap();
        assert_eq!(codec::decode(3, kind, &payload).unwrap(), event);
        let table = event.to_lua(&lua).unwrap();
        assert_eq!(table.get::<String>("kind").unwrap(), kind);
        assert_eq!(table.get::<i64>("char_id").unwrap(), 1);
        if let GameEvent::FactionWarfareComplexCaptured { .. } = event {
            assert_eq!(table.get::<i64>("previous_owner").unwrap(), FACTION_GALLENTE);
            assert_eq!(table.get::<i64>("faction").unwrap(), FACTION_CALDARI);
        }
        let key = SourceKey::canonical(kind, "2:1", 0);
        assert_eq!(source_key(&event).unwrap(), key.as_str());
        let mut stored = EventEnvelope { event_id: "event".into(), event: event.clone(), schema_version: 3,
            kind: kind.into(), payload, occurred_at: 9, recorded_at: 10, source_namespace: "business".into(),
            source_key: key.as_str().into(), ordinal: 0, context: serde_json::to_string(&context()).unwrap(),
            causation: None, origin: "natural".into(), subject_character_id: Some(1) };
        assert!(receipt_matches(&stored, &key, &event).unwrap());
        stored.subject_character_id = Some(8);
        assert!(!receipt_matches(&stored, &key, &event).unwrap());
        stored.subject_character_id = Some(1);
        stored.origin = "qa".into();
        assert!(!receipt_matches(&stored, &key, &event).unwrap());
        stored.origin = "natural".into();
        stored.source_key = format!("{kind}:2:8");
        assert!(!receipt_matches(&stored, &SourceKey::canonical(kind, "2:8", 0), &event).unwrap());
    }
}

#[test]
fn contradictory_or_administrative_facts_are_rejected_in_both_directions() {
    for event in events() {
        let mut value = serde_json::to_value(&event).unwrap();
        value[event.kind()]["context"]["origin"] = "Qa".into();
        let bad: GameEvent = serde_json::from_value(value.clone()).unwrap();
        assert!(codec::encode(&bad).is_err());
        assert!(codec::decode(3, event.kind(), &value.to_string()).is_err());
    }
    let [mut captured, mut defended, mut kill] = events();
    if let GameEvent::FactionWarfareComplexCaptured { previous_owner, faction, .. } = &mut captured { *previous_owner = *faction; }
    if let GameEvent::FactionWarfareComplexDefended { faction, .. } = &mut defended { *faction = FACTION_GALLENTE; }
    if let GameEvent::FactionWarfareMostDamageKill { victim, .. } = &mut kill { victim.faction_id = Some(FACTION_CALDARI); }
    for bad in [captured, defended, kill] { assert!(codec::encode(&bad).is_err()); }
}

#[test]
fn loyalty_schema_three_keeps_mission_rewards_and_adds_only_faction_warfare() {
    use infinity_service::facts::LoyaltyReason;
    for (reason, label) in [(LoyaltyReason::MissionReward, "mission_reward"), (LoyaltyReason::FactionWarfare, "faction_warfare")] {
        let event = GameEvent::LoyaltyPointsEarned { char_id: 1, issuer_id: 2, amount: 3, reason, occurred_at: 9, context: context() };
        let payload = codec::encode(&event).unwrap();
        assert_eq!(codec::decode(3, event.kind(), &payload).unwrap(), event);
        assert_eq!(event.to_lua(&mlua::Lua::new()).unwrap().get::<String>("reason").unwrap(), label);
    }
    let old = r#"{"MissionCompleted":{"char_id":1,"agent_id":2,"mission_id":3}}"#;
    assert!(matches!(codec::decode(3, "MissionCompleted", old).unwrap(), GameEvent::MissionCompleted { details: None, .. }));
    let event = GameEvent::LoyaltyPointsEarned { char_id: 1, issuer_id: 2, amount: 3,
        reason: LoyaltyReason::GmAdjustment, occurred_at: 9, context: context() };
    assert!(codec::encode(&event).is_err());
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database"]
async fn canonical_facts_journal_with_frozen_metadata_and_replay_once() {
    use crate::{db::outbox::Outbox, progress::{prepare_batch, Registry}};
    let cfg = crate::tests::database::test_database();
    let (client, connection) = cfg.to_pg_config().unwrap().connect(tokio_postgres::NoTls).await.unwrap();
    let mut wrapper = deadpool_postgres::ClientWrapper::new(client, tokio::spawn(async move { connection.await.unwrap(); }));
    let tx = crate::db::Transaction::from(wrapper.transaction().await.unwrap());
    let registry = Registry::default();
    for mut event in events() {
        let id = infinity_core::time::filetime_now();
        match &mut event {
            GameEvent::FactionWarfareComplexCaptured { site_id, .. }
            | GameEvent::FactionWarfareComplexDefended { site_id, .. } => *site_id = id,
            GameEvent::FactionWarfareMostDamageKill { loss_id, .. } => *loss_id = id,
            _ => unreachable!(),
        }
        let identity = format!("{id}:1");
        let key = SourceKey::canonical(event.kind(), &identity, 0);
        let mut missing: Outbox = Outbox::default();
        missing.event(event.clone());
        assert!(prepare_batch(&mut missing, &tx, 1, &registry).await.is_err());
        let mut wrong: Outbox = Outbox::default();
        wrong.event_from(SourceKey::canonical(event.kind(), format!("{id}:8"), 0), event.clone());
        assert!(prepare_batch(&mut wrong, &tx, 1, &registry).await.is_err());
        let mut first: Outbox = Outbox::default();
        first.event_from(SourceKey::canonical(event.kind(), &identity, 0), event.clone());
        assert!(prepare_batch(&mut first, &tx, 1, &registry).await.unwrap().contains(key.as_str()));
        let stored = crate::dao::progress::source(&tx, "business", key.as_str()).await.unwrap().unwrap();
        assert_eq!((stored.schema_version, stored.ordinal, stored.occurred_at, stored.subject_character_id), (3, 0, 9, Some(1)));
        assert_eq!(stored.origin, "natural");
        assert_eq!(serde_json::from_str::<FactContext>(&stored.context).unwrap(), context());
        assert_eq!(codec::decode(stored.schema_version, &stored.kind, &stored.payload).unwrap(), event);
        let mut replay: Outbox = Outbox::default();
        replay.event_from(SourceKey::canonical(event.kind(), &identity, 0), event);
        assert!(!prepare_batch(&mut replay, &tx, 2, &registry).await.unwrap().contains(key.as_str()));
    }
    tx.rollback().await.unwrap();
}
