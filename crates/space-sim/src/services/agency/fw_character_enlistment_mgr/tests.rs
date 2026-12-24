use marshal::Value;
use infinity_service::call::Call;
use infinity_core::consts::WARFARE_FACTIONS;
use crate::services::{self}; use infinity_service::call::CallError;
use infinity_core::messages;

async fn snapshot(db: &crate::db::Db, character: i64) -> String {
    db.query_one("SELECT (SELECT row_to_json(c)::text FROM game.characters c WHERE character_id=$1) || '|' || (SELECT COALESCE(string_agg(row_to_json(i)::text, '' ORDER BY item_id), '') FROM game.items i WHERE owner_id=$1) || '|' || (SELECT COALESCE(string_agg(row_to_json(s)::text, '' ORDER BY type_id), '') FROM game.skills s WHERE character_id=$1) || '|' || (SELECT COALESCE(string_agg(row_to_json(q)::text, '' ORDER BY position), '') FROM game.skill_queue q WHERE character_id=$1) || '|' || (SELECT COALESCE(string_agg(row_to_json(j)::text, '' ORDER BY job_id), '') FROM game.jobs j WHERE job_id LIKE '%' || $1::text || '%' OR payload LIKE '%' || $1::text || '%') AS state", &[&character]).await.unwrap().get("state")
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn direct_whitelist_standing_organization_cooldown_and_restart() {
    use infinity_core::consts::{FACTION_CALDARI, ROLE_DIRECTOR};
    use infinity_social::facwar::{membership, organizations};
    use crate::db::outbox::{Outbox, dispatch_world};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = services::tests::fixture::create(&db).await.unwrap();
    let foreign = services::tests::fixture::create(&db).await.unwrap();
    let corporation = services::tests::fixture::create_corporation(&db, fixture.character, 1).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        services::tests::fixture::assign_corporation(&test_db, fixture.character, corporation, ROLE_DIRECTOR).await.unwrap();
        services::tests::fixture::seed_skill(&test_db, fixture.character).await.unwrap();
        for owner in [fixture.character, foreign.character] {
            infinity_storage::dao::items::transfers::insert(&test_db, 1, owner, owner, infinity_core::consts::FLAG_HANGAR, 3).await.unwrap();
        }
        let (mut client, peer) = services::tests::client(test_db.clone(), fixture.character).await;
        client.login.user_id = fixture.account;
        client.session.apply(vec![("corpid", Value::Int(corporation))]);
        services::tests::fixture::organization_content(&test_db, &client.sde, &client.world).await;
        let station = client.sde.map.stations().find(|s| client.sde.facwar.can_enlist_at_station(&client.sde.map, &client.sde.npc_corporations, s.station_id, FACTION_CALDARI)).unwrap();
        test_db.execute("UPDATE game.characters SET station_id=$2 WHERE character_id=$1", &[&fixture.character, &station.station_id]).await.unwrap();
        let kwargs = Value::Dict(vec![]);
        let args = [Value::Int(FACTION_CALDARI)];
        let rpc = |method, args| Call { request: None, service: "fwCharacterEnlistmentMgr", method, args, kwargs: &kwargs, bound: false, bind_params: None };
        client.session.apply(vec![("corpid", Value::Int(1_000_001))]);
        assert_eq!(services::dispatch(&mut client, &rpc("GetCorpAllowedEnlistmentFactions", &[])).await.unwrap(), Value::list(WARFARE_FACTIONS.map(Value::Int)));
        client.session.apply(vec![("corpid", Value::Int(corporation))]);
        assert_eq!(services::dispatch(&mut client, &rpc("GetCorpAllowedEnlistmentFactions", &[])).await.unwrap(), Value::list([]));
        let before = snapshot(&test_db, fixture.character).await;
        let foreign_before = snapshot(&test_db, foreign.character).await;
        let outbox = client.outbox.len();
        let request = rpc("CreateMyDirectEnlistment", &args);
        let actual = services::dispatch(&mut client, &request).await;
        services::tests::capture_call(&request, &actual);
        let Err(CallError::User { msg, dict }) = actual else { panic!("empty whitelist must refuse") };
        assert_eq!(msg, messages::MSG_CUSTOM_NOTIFY);
        assert_eq!(dict, vec![("notify".into(), Value::unicode(messages::faction_warfare::WHITELIST))]);
        let error = infinity_service::values::user_error(&msg, dict);
        assert_eq!(marshal::loads(&marshal::dumps(&error)).unwrap(), error);
        assert_eq!(snapshot(&test_db, fixture.character).await, before);
        assert_eq!(snapshot(&test_db, foreign.character).await, foreign_before);
        assert_eq!(client.outbox.len(), outbox);
        assert_eq!(peer.try_read(&mut [0]).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
        let selected = [Value::list([Value::Int(FACTION_CALDARI)])];
        assert_eq!(services::dispatch(&mut client, &rpc("SetMyCorpAllowedEnlistmentFactions", &selected)).await.unwrap(), Value::None);
        assert_eq!(services::dispatch(&mut client, &rpc("GetCorpAllowedEnlistmentFactions", &[])).await.unwrap(), selected[0]);
        infinity_storage::dao::characters::standings::set(&test_db, fixture.character, FACTION_CALDARI, -1.0).await.unwrap();
        let before_standing_refusal = snapshot(&test_db, fixture.character).await;
        let request = rpc("CreateMyDirectEnlistment", &args);
        let actual = services::dispatch(&mut client, &request).await;
        services::tests::capture_call(&request, &actual);
        assert!(matches!(actual, Err(CallError::User { .. })));
        assert_eq!(snapshot(&test_db, fixture.character).await, before_standing_refusal);
        infinity_storage::dao::characters::standings::set(&test_db, fixture.character, FACTION_CALDARI, 0.0).await.unwrap();
        let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
        client.notify_tx = sender.clone();
        client.session.apply(vec![("userid", Value::Int(fixture.account))]);
        let presence_identity = infinity_service::identity::Identity::from_session(&client.session);
        let before_join = infinity_core::session::OnlineSession::from_session(&client.session).unwrap();
        services::presence::online(&presence_identity, &client.world, &client.chat, sender.clone(), None, before_join.clone());
        assert_eq!(client.world.online_session(fixture.character).unwrap().faction_id, None);
        let request = rpc("CreateMyDirectEnlistment", &args);
        let actual = services::dispatch(&mut client, &request).await;
        services::tests::capture_call(&request, &actual);
        assert_eq!(actual.unwrap(), Value::None);
        let enrolled = Value::tuple([Value::Int(FACTION_CALDARI), Value::Int(FACTION_CALDARI), Value::None]);
        let request = rpc("GetMyEnlistment", &[]);
        let actual = services::dispatch(&mut client, &request).await;
        services::tests::capture_call(&request, &actual);
        assert_eq!(actual.unwrap(), enrolled);
        let mut enlistment_notice = None;
        while let Ok((name, args)) = notices.try_recv() {
            if name == "OnEnlistmentStateUpdated" {
                services::tests::capture_notice(&name, &args);
                enlistment_notice = Some(args);
            }
        }
        assert_eq!(enlistment_notice, Some(vec![Value::Int(FACTION_CALDARI),Value::Int(FACTION_CALDARI),Value::None]));
        assert_eq!(client.world.online_session(fixture.character).unwrap().faction_id, Some(FACTION_CALDARI));
        services::presence::online(&presence_identity, &client.world, &client.chat, sender.clone(), Some(&before_join), before_join.clone());
        let after_late_join = client.world.online_session(fixture.character).unwrap();
        assert_eq!(after_late_join.faction_id, Some(FACTION_CALDARI));
        assert_eq!(after_late_join.session_id, before_join.session_id);
        let rank_call = |method| Call { request: None, service:"facWarMgr", method, args:&[], kwargs:&kwargs, bound:false, bind_params:None };
        let militia = client.sde.facwar.militia_corporation(FACTION_CALDARI).unwrap();
        infinity_storage::dao::characters::standings::set(&test_db, fixture.character, militia, 4.5).await.unwrap();
        let rank = services::dispatch(&mut client, &rank_call("GetMyCharacterRankInfo")).await.unwrap();
        assert_eq!(infinity_service::values::value_field(&rank,"currentRank"), Some(&Value::Int(4)));
        infinity_storage::dao::characters::standings::set(&test_db, fixture.character, militia, 1.0).await.unwrap();
        assert_eq!(services::dispatch(&mut client, &rank_call("CheckForRankChange")).await.unwrap(), Value::Int(1));
        let overview = services::dispatch(&mut client, &rank_call("GetMyCharacterRankOverview")).await.unwrap();
        let Value::List(rows) = overview else { panic!("rank history") };
        assert_eq!(infinity_service::values::value_field(&rows[0],"highestRank"), Some(&Value::Int(4)));
        let (mut reconnect, _) = services::tests::client(test_db.clone(), fixture.character).await;
        assert_eq!(services::dispatch(&mut reconnect, &rpc("GetMyEnlistment", &[])).await.unwrap(), enrolled);
        let org = |method| Call { request: None, service: "facWarMgr", method, args: &args, kwargs: &kwargs, bound: false, bind_params: None };
        assert!(matches!(services::dispatch(&mut client, &org("JoinFactionAsCorporation")).await, Err(CallError::User { .. })));
        let before_leave = client.world.online_session(fixture.character).unwrap();
        let request = rpc("RemoveMyDirectEnlistment", &[]);
        let actual = services::dispatch(&mut client, &request).await;
        services::tests::capture_call(&request, &actual);
        actual.unwrap();
        assert_eq!(client.world.online_session(fixture.character).unwrap().faction_id, None);
        services::presence::online(&presence_identity, &client.world, &client.chat, sender.clone(), Some(&before_leave), before_leave.clone());
        let after_late_leave = client.world.online_session(fixture.character).unwrap();
        assert_eq!(after_late_leave.faction_id, None);
        assert_eq!(after_late_leave.session_id, before_leave.session_id);
        let due = membership::resolve_in(&test_db, fixture.character).await.unwrap().cooldown_until;
        assert!(due > infinity_core::time::filetime_now());
        let request = rpc("GetMyDirectEnlistmentCooldownTimestamp", &[]);
        let actual = services::dispatch(&mut reconnect, &request).await;
        services::tests::capture_call(&request, &actual);
        assert_eq!(actual.unwrap(), Value::Int(due));
        assert!(matches!(services::dispatch(&mut client, &rpc("CreateMyDirectEnlistment", &args)).await, Err(CallError::User { .. })));
        test_db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move { membership::clear_cooldown_in(tx,outbox,fixture.character,due,due).await }), |v,outbox| std::future::ready(dispatch_world(v,outbox,&client.world))).await.unwrap();
        let request = rpc("GetMyDirectEnlistmentCooldownTimestamp", &[]);
        let actual = services::dispatch(&mut reconnect, &request).await;
        services::tests::capture_call(&request, &actual);
        assert_eq!(actual.unwrap(), Value::Int(0));
        let mut cleared = false;
        while let Ok((name,args)) = notices.try_recv() {
            if matches!(name.as_str(), "OnEnlistmentStateUpdated" | "OnEnlistmentCooldownCleared") { services::tests::capture_notice(&name, &args); }
            if name == "OnEnlistmentCooldownCleared" { assert!(args.is_empty()); cleared = true; }
        }
        assert!(cleared);
        let request = org("JoinFactionAsCorporation");
        let actual = services::dispatch(&mut client, &request).await;
        services::tests::capture_call(&request, &actual);
        actual.unwrap();
        let pending = organizations::status_in(&test_db, corporation).await.unwrap().unwrap();
        assert_eq!(membership::resolve_in(&test_db, fixture.character).await.unwrap().faction_id, None);
        let request = rank_call("GetCorpFactionalWarStatus");
        let actual = services::dispatch(&mut client, &request).await;
        services::tests::capture_call(&request, &actual);
        let status = actual.unwrap();
        assert_eq!(infinity_service::values::value_field(&status,"status"),Some(&Value::Int(infinity_storage::dao::facwar::organizations::JOINING)));
        assert_eq!(infinity_service::values::value_field(&status,"factionID"),Some(&Value::Int(FACTION_CALDARI)));
        assert!(infinity_service::values::value_field(&status,"startDate").and_then(Value::as_int).is_some_and(|date| date > 0));
        let Value::List(pending_corps) = services::dispatch(&mut client, &org("GetFactionCorporations")).await.unwrap() else { panic!("faction corporations") };
        assert!(!pending_corps.contains(&Value::Int(corporation)));
        assert!(pending_corps.contains(&Value::Int(militia)));
        assert!(matches!(services::dispatch(&mut client, &rpc("CreateMyDirectEnlistment", &args)).await, Err(CallError::User { .. })));
        services::dispatch(&mut client, &org("WithdrawJoinFactionAsCorporation")).await.unwrap();
        services::dispatch(&mut client, &org("JoinFactionAsCorporation")).await.unwrap();
        let pending = organizations::status_in(&test_db, corporation).await.unwrap().unwrap_or(pending);
        let deadline = pending.transition_at.unwrap();
        test_db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move { organizations::transition_in(tx, outbox, corporation, deadline, deadline).await }), |v, outbox| std::future::ready(dispatch_world(v, outbox, &client.world))).await.unwrap();
        assert_eq!(membership::resolve_in(&test_db, fixture.character).await.unwrap().faction_id, Some(FACTION_CALDARI));
        let Value::List(active_corps) = services::dispatch(&mut client, &org("GetFactionCorporations")).await.unwrap() else { panic!("faction corporations") };
        assert!(active_corps.contains(&Value::Int(corporation)));
        assert_eq!(active_corps.iter().filter(|id| **id == Value::Int(militia)).count(), 1);
        services::dispatch(&mut client, &org("LeaveFactionAsCorporation")).await.unwrap();
        assert_eq!(membership::resolve_in(&test_db, fixture.character).await.unwrap().faction_id, Some(FACTION_CALDARI));
        let Value::List(leaving_corps) = services::dispatch(&mut client, &org("GetFactionCorporations")).await.unwrap() else { panic!("faction corporations") };
        assert!(leaving_corps.contains(&Value::Int(corporation)));
        services::dispatch(&mut client, &org("WithdrawLeaveFactionAsCorporation")).await.unwrap();
        assert_eq!(snapshot(&test_db, foreign.character).await, foreign_before);
    }).await;
    db.execute("DELETE FROM game.corp_enlistment_factions WHERE corporation_id=$1", &[&corporation]).await.unwrap();
    services::tests::fixture::cleanup_corporation(&db, corporation, &[fixture.character], 0).await.unwrap();
    services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    services::tests::fixture::cleanup(&db, foreign).await.unwrap();
    result.unwrap();
}
