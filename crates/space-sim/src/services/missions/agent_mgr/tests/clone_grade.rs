//! Clone-grade admission through real agent conversations and mission acceptance.
use super::*;
use infinity_service::subscriptions::{ALPHA, OMEGA};

async fn conversation_action(c: &mut Client, agent: i64, action: Option<i64>) -> CallResult {
    let bind = Value::Int(agent);
    let kwargs = Value::None;
    let args = [action.map_or(Value::None, Value::Int)];
    let call = Call { request: None, service: "agentMgr", method: "DoAction", args: &args,
        kwargs: &kwargs, bound: true, bind_params: Some(&bind) };
    dispatch(c, &call).await.expect("bound agent conversation")
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn clone_grade_blocks_high_level_dialogue_and_acceptance_without_side_effects() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let (mut c, _peer) = client(db.clone(), f.character).await;
        let basic = *agents().values().find(|a| a.type_id == AGENT_TYPE_BASIC && a.level == 4
            && c.sde.map.station(a.station_id).is_some()).expect("level four station agent");
        let low = agents().values().find(|a| a.type_id == AGENT_TYPE_BASIC && a.level == 3
            && c.sde.map.station(a.station_id).is_some()).expect("level three station agent");
        db.execute("INSERT INTO game.account_clone_grades (user_id,grade) VALUES ($1,$2) ON CONFLICT (user_id) DO UPDATE SET grade=EXCLUDED.grade,omega_until=NULL,grace_until=NULL", &[&f.account, &ALPHA]).await.unwrap();
        conversation_action(&mut c, low.id, None).await.unwrap();
        c.outbox.clear();
        let before = fixture::mission_fingerprint(&db, f.character).await.unwrap();
        let representatives: BTreeMap<_, _> = agents().values().filter(|a| a.level >= RESTRICTED_AGENT_LEVEL)
            .map(|agent| (agent.type_id, agent)).collect();
        for agent in representatives.values() {
            for action in [None, Some(ACT_REQUEST), Some(ACT_ACCEPT), Some(ACT_COMPLETE)] {
                let error = conversation_action(&mut c, agent.id, action).await.unwrap_err();
                assert!(matches!(error, CallError::User { msg, dict } if msg == messages::MSG_CUSTOM_NOTIFY
                    && dict == vec![("notify".into(), Value::unicode(messages::missions::ALPHA_AGENT_LEVEL))]));
            }
        }
        assert_eq!(fixture::mission_fingerprint(&db, f.character).await.unwrap(), before);
        assert!(c.outbox.is_empty());
        // Default Omega and finite Omega still in grace must both open the conversation.
        db.execute("UPDATE game.account_clone_grades SET grade=$2 WHERE user_id=$1", &[&f.account, &OMEGA]).await.unwrap();
        conversation_action(&mut c, basic.id, None).await.unwrap();
        let now = filetime_now();
        let grace = now + infinity_core::consts::FILETIME_DAY;
        db.execute("UPDATE game.account_clone_grades SET omega_until=$2,grace_until=$3 WHERE user_id=$1", &[&f.account, &(now - 1), &grace]).await.unwrap();
        conversation_action(&mut c, basic.id, None).await.unwrap();
        for id in [basic.id, basic.corp_id, basic.faction_id] {
            infinity_storage::dao::characters::standings::set(&db, f.character, id, 10.0).await.unwrap();
        }
        conversation_action(&mut c, basic.id, Some(ACT_REQUEST)).await.unwrap();
        let offered = mission_with(&c, basic.id).await.unwrap().expect("Omega offer");
        assert_eq!(offered.state, STATE_OFFERED);
        let expired = now - 1;
        db.execute("UPDATE game.account_clone_grades SET grace_until=$2 WHERE user_id=$1", &[&f.account, &expired]).await.unwrap();
        let before = fixture::mission_fingerprint(&db, f.character).await.unwrap();
        assert!(conversation_action(&mut c, basic.id, Some(ACT_ACCEPT)).await.is_err());
        assert_eq!(fixture::mission_fingerprint(&db, f.character).await.unwrap(), before);
        db.execute("UPDATE game.account_clone_grades SET grace_until=$2 WHERE user_id=$1", &[&f.account, &grace]).await.unwrap();
        conversation_action(&mut c, basic.id, Some(ACT_ACCEPT)).await.unwrap();
        assert_eq!(mission_with(&c, basic.id).await.unwrap().unwrap().state, STATE_ACCEPTED);
    }).await;
    db.execute("DELETE FROM game.standings WHERE char_id=$1", &[&f.character]).await.unwrap();
    fixture::cleanup(&db, f).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
