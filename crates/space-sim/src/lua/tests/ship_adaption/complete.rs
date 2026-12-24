//! Player-flow coverage for repository Lua claims, real inventory and retained Fit effects.
//! Synthetic policy selects an actual SDE passive; no modifier or success result is injected.
use super::*;
use infinity_core::consts::{FLAG_HANGAR, ROLE_QA};
use infinity_storage::dao::{items, ship_adaption};
use crate::services::fit::Fit;
use infinity_dogma::Key;

type Notice = (String, Vec<Value>);
struct Notices { receiver: tokio::sync::mpsc::UnboundedReceiver<Notice>, case: &'static str, ordinal: u64 }
impl Notices {
    fn record(&mut self, notice: Notice) -> Notice {
        self.ordinal += 1;
        if matches!(notice.0.as_str(), "OnTreeResponsed" | "OnMissionResponsed" | "OnUserResponsed" | "OnActiveMissionChanged" | "OnMissionProgressAdded") {
            let payload = std::str::from_utf8(notice.1[0].as_bytes().unwrap()).unwrap();
            println!("SHIP_ADAPTION_NOTICE {}", serde_json::json!({ "case": self.case, "event": &notice.0, "ordinal": self.ordinal, "payload": payload }));
        }
        notice
    }
    async fn recv(&mut self) -> Option<Notice> { let notice = self.receiver.recv().await?; Some(self.record(notice)) }
    fn try_recv(&mut self) -> Result<Notice, tokio::sync::mpsc::error::TryRecvError> { self.receiver.try_recv().map(|notice| self.record(notice)) }
}

fn material(item: i64, type_id: i32, quantity: i64) -> Value {
    Value::instance("utillib.KeyVal", [("item_id", Value::Int(item)), ("item_type", Value::Int(i64::from(type_id))), ("quantity", Value::Int(quantity))])
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run in its own process"]
async fn purchase_rolls_back_assets_then_publishes_real_fit_and_dual_qa_claim() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = crate::services::tests::fixture::create(&db).await.unwrap();
    let (mut client, _peer) = crate::services::tests::client(db.clone(), owner.character).await;
    client.login.user_id = owner.account;
    let fixture = fixture::create_complete(&db, client.sde.clone(), client.world.clone()).await;
    assert!(crate::lua::CATALOGUE.set(fixture.catalogue.clone()).is_ok());
    let (hull_type, skill, attribute) = fixture.passive.unwrap();
    let hull = items::creation::rookie_ship(&db, hull_type, owner.character, fixture.station, FLAG_HANGAR).await.unwrap();
    db.execute("UPDATE game.characters SET station_id=$2,ship_id=$3 WHERE character_id=$1", &[&owner.character, &fixture.station, &hull]).await.unwrap();
    client.session.apply(vec![("stationid", Value::Int(fixture.station)), ("shipid", Value::Int(hull)), ("role", Value::Int(0))]);
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let mut notices = Notices { receiver, case: "purchase", ordinal: 0 };
    client.notify_tx = sender.clone();
    client.world.register_pilot(owner.character, sender);
    let stack = items::transfers::insert(&db, fixture.chip_unquoted, owner.character, fixture.station, FLAG_HANGAR, 8).await.unwrap();
    let offered = || Value::List(vec![material(stack, fixture.chip_unquoted, 2)]);
    let before = ship_adaption::full_snapshot(&db, owner.character).await.unwrap();
    let baseline = Fit::load(&db, fixture.sde.clone(), owner.character, hull).await.unwrap();
    // The item quantity write happens before the chip debit; failure must restore both.
    assert!(rpc(&mut client, &fixture.host, "call_unlock_node", &[Value::Int(2), offered()]).await.is_err());
    assert_eq!(items::loading::load_items(&db, items::loading::ItemQuery::Id(stack)).await.unwrap()[0].quantity, 8);
    assert_eq!(ship_adaption::full_snapshot(&db, owner.character).await.unwrap(), before);
    assert!(notices.try_recv().is_err());
    let injector = items::transfers::insert(&db, fixture.injector, owner.character, fixture.station, FLAG_HANGAR, 2).await.unwrap();
    rpc(&mut client, &fixture.host, "InjectChips", &[Value::Int(injector), Value::Int(2)]).await.unwrap();
    while notices.try_recv().is_ok() {}
    // A plain empty list cannot bypass a nonzero physical recipe.
    assert!(rpc(&mut client, &fixture.host, "call_unlock_node", &[Value::Int(2), Value::List(vec![])]).await.is_err());
    assert_eq!(items::loading::load_items(&db, items::loading::ItemQuery::Id(stack)).await.unwrap()[0].quantity, 8);
    rpc(&mut client, &fixture.host, "call_unlock_node", &[Value::Int(2), offered()]).await.unwrap();
    assert_eq!(notices.recv().await.unwrap().0, "OnItemChange");
    assert_eq!(notices.recv().await.unwrap().0, "OnUserResponsed");
    let (event, args) = notices.recv().await.unwrap();
    assert_eq!(event, "OnTreeResponsed");
    let tree = prost_reflect::DynamicMessage::parse_text_format(crate::gateway::message::pool().get_message_by_name("eve.shipadaption.Responsed").unwrap(), std::str::from_utf8(args[0].as_bytes().unwrap()).unwrap()).unwrap();
    let values = tree.get_field_by_name("unlock_nodes").unwrap();
    let prost_reflect::Value::List(nodes) = values.as_ref() else { panic!("nodes") };
    assert_eq!(nodes.len(), 1);
    let after = ship_adaption::full_snapshot(&db, owner.character).await.unwrap();
    assert_eq!((after.nodes[0].node_id, after.nodes[0].level), (2, 1));
    assert_eq!(after.ledger.chips.iter().find(|row| row.type_id == fixture.chip).unwrap().balance, 1);
    assert_eq!(items::loading::load_items(&db, items::loading::ItemQuery::Id(stack)).await.unwrap()[0].quantity, 6);
    let fitted = Fit::load(&db, fixture.sde.clone(), owner.character, hull).await.unwrap();
    assert_ne!(fitted.dogma.value(Key::Ship, attribute), baseline.dogma.value(Key::Ship, attribute));
    assert!(fitted.dogma.source_type(Key::Adaption(skill)).is_some());
    assert!(fitted.dogma.source_type(Key::Skill(skill)).is_none());
    let other_type = fixture.sde.types.iter().find(|ty| ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP) && ty.type_id != hull_type).unwrap().type_id;
    let other = items::creation::rookie_ship(&db, other_type, owner.character, fixture.station, FLAG_HANGAR).await.unwrap();
    let excluded = Fit::load(&db, fixture.sde.clone(), owner.character, other).await.unwrap();
    assert!(excluded.dogma.source_type(Key::Adaption(skill)).is_none());
    let cold = Fit::load(&db, fixture.sde.clone(), owner.character, hull).await.unwrap();
    assert_eq!(cold.dogma.value(Key::Ship, attribute), fitted.dogma.value(Key::Ship, attribute));
    while notices.try_recv().is_ok() {}
    let assigned = ship_adaption::full_snapshot(&db, owner.character).await.unwrap();
    assert!(assigned.missions.is_empty());
    assert!(rpc(&mut client, &fixture.host, "call_unlock_node", &[Value::Int(3), Value::List(vec![])]).await.is_err());
    assert!(rpc(&mut client, &fixture.host, "call_finish_node_mission", &[Value::Int(3)]).await.is_err());
    client.login.role = ROLE_QA;
    client.session.apply(vec![("role", Value::Int(ROLE_QA))]);
    assert!(rpc(&mut client, &fixture.host, "call_finish_node_mission", &[Value::Int(3)]).await.is_err());
    assert_eq!(ship_adaption::full_snapshot(&db, owner.character).await.unwrap(), assigned);
    assert!(notices.try_recv().is_err());
    db.execute("UPDATE game.accounts SET role=$2 WHERE user_id=$1", &[&owner.account, &ROLE_QA]).await.unwrap();
    client.login.role = 0;
    client.session.apply(vec![("role", Value::Int(0))]);
    assert!(rpc(&mut client, &fixture.host, "call_finish_node_mission", &[Value::Int(3)]).await.is_err());
    assert_eq!(ship_adaption::full_snapshot(&db, owner.character).await.unwrap(), assigned);
    client.login.role = ROLE_QA;
    client.session.apply(vec![("role", Value::Int(ROLE_QA))]);
    rpc(&mut client, &fixture.host, "call_finish_node_mission", &[Value::Int(3)]).await.unwrap();
    assert_eq!(notices.recv().await.unwrap().0, "OnMissionProgressAdded");
    assert_eq!(notices.recv().await.unwrap().0, "OnMissionResponsed");
    assert_eq!(notices.recv().await.unwrap().0, "OnTreeResponsed");
    let finished = ship_adaption::full_snapshot(&db, owner.character).await.unwrap();
    assert_eq!(finished.missions[0].progress, 2);
    assert!(!finished.missions[0].active && !finished.missions[0].completed);
    assert!(ship_adaption::missions::intervals(&db, owner.character).await.unwrap().is_empty(), "QA initialization must not fabricate a natural active interval");
    rpc(&mut client, &fixture.host, "call_finish_node_mission", &[Value::Int(3)]).await.unwrap();
    assert_eq!(ship_adaption::full_snapshot(&db, owner.character).await.unwrap(), finished);
    assert!(notices.try_recv().is_err(), "already Ready QA call adds no progress or duplicate notices");
    rpc(&mut client, &fixture.host, "call_unlock_node", &[Value::Int(3), Value::List(vec![])]).await.unwrap();
    assert_eq!(notices.recv().await.unwrap().0, "OnUserResponsed");
    assert_eq!(notices.recv().await.unwrap().0, "OnTreeResponsed");
    assert_eq!(notices.recv().await.unwrap().0, "OnMissionResponsed");
    let claimed = ship_adaption::full_snapshot(&db, owner.character).await.unwrap();
    assert!(claimed.missions[0].completed && !claimed.missions[0].active);
    assert_eq!(claimed.nodes.iter().find(|row| row.node_id == 3).unwrap().level, 1);
    assert!(rpc(&mut client, &fixture.host, "call_unlock_node", &[Value::Int(3), Value::List(vec![])]).await.is_err());
    assert_eq!(ship_adaption::full_snapshot(&db, owner.character).await.unwrap(), claimed);
    crate::services::tests::fixture::cleanup(&db, owner).await.unwrap();
}

/// The shared hull/gate fixtures are compiled in tests-ships; the real RPC host
/// fixture is tests-lua. This is the only scenario needing their intersection.
#[cfg(feature = "tests-ships")]
#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run in its own process"]
async fn natural_gate_receipts_survive_disabled_lua_and_claim_updates_resident_fit() {
    use crate::services::{tests::fixture::travel::{admit_fixture_ship, gate_pair_where}, ship::transition_fixture::{approach_station, APPROACH_CLEARANCE}};
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let registration = crate::progress::ship_adaption::registration();
    let registry = crate::progress::tests::fixture_registry(&db, crate::progress::Registry::new(vec![], vec![registration]).unwrap()).await;
    let db = db.with_progress_registry(registry);
    let owner = crate::services::tests::fixture::create(&db).await.unwrap();
    let (mut client, _peer) = crate::services::tests::client(db.clone(), owner.character).await;
    client.login.user_id = owner.account;
    let fixture = fixture::create_complete(&db, client.sde.clone(), client.world.clone()).await;
    // The local host handles newly admitted writes. Historical delivery uses
    // only the production startup catalogue and the process's disabled default.
    assert!(!crate::lua::enabled());
    crate::lua::initialize_content(&fixture.host.config, &db, &fixture.sde).await.unwrap();
    let (_, skill, attribute) = fixture.passive.unwrap();
    let hull_type = fixture.mission_hull.unwrap();
    let hull = items::creation::rookie_ship(&db, hull_type, owner.character, fixture.station, FLAG_HANGAR).await.unwrap();
    db.execute("UPDATE game.characters SET station_id=$2,ship_id=$3 WHERE character_id=$1", &[&owner.character, &fixture.station, &hull]).await.unwrap();
    client.session.apply(vec![("userid", Value::Int(owner.account)), ("corpid", Value::Int(1)), ("stationid", Value::Int(fixture.station)), ("shipid", Value::Int(hull))]);
    let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
    let mut notices = Notices { receiver, case: "natural_gate", ordinal: 0 };
    client.notify_tx = sender.clone();
    client.world.register_pilot(owner.character, sender.clone());
    let injector = items::transfers::insert(&db, fixture.injector, owner.character, fixture.station, FLAG_HANGAR, 1).await.unwrap();
    rpc(&mut client, &fixture.host, "InjectChips", &[Value::Int(injector), Value::Int(1)]).await.unwrap();
    let stack = items::transfers::insert(&db, fixture.chip_unquoted, owner.character, fixture.station, FLAG_HANGAR, 2).await.unwrap();
    rpc(&mut client, &fixture.host, "call_unlock_node", &[Value::Int(2), Value::List(vec![material(stack, fixture.chip_unquoted, 2)])]).await.unwrap();
    rpc(&mut client, &fixture.host, "call_assign_mission", &[Value::Int(3)]).await.unwrap();
    let first_interval = ship_adaption::missions::intervals(&db, owner.character).await.unwrap();
    rpc(&mut client, &fixture.host, "call_assign_mission", &[Value::Int(3)]).await.unwrap();
    assert_eq!(ship_adaption::missions::intervals(&db, owner.character).await.unwrap(), first_interval);
    let (from, to, origin, destination) = gate_pair_where(&fixture.sde, |origin, destination| {
        [origin, destination].into_iter().all(|id| infinity_sde::dungeons::system_info(&fixture.sde.map, id).is_some_and(|system| system.class != 7))
    });
    let origin_data = fixture.sde.map.system(origin).unwrap();
    db.execute("UPDATE game.items SET location_id=$2,flag_id=0,x=0,y=0,z=0 WHERE item_id=$1", &[&hull, &origin]).await.unwrap();
    db.execute("UPDATE game.characters SET station_id=NULL,solar_system_id=$2,constellation_id=$3,region_id=$4 WHERE character_id=$1", &[&owner.character, &origin, &origin_data.constellation_id, &origin_data.region_id]).await.unwrap();
    client.session.apply(vec![("stationid", Value::None), ("solarsystemid", Value::Int(origin)), ("solarsystemid2", Value::Int(origin)),
        ("constellationid", Value::Int(origin_data.constellation_id.unwrap())), ("regionid", Value::Int(origin_data.region_id.unwrap()))]);
    admit_fixture_ship(&db, &client.world, origin, owner.character, hull, true).await;
    let online = infinity_core::session::OnlineSession::from_session(&client.session).unwrap();
    crate::services::presence::online(&infinity_service::identity::Identity::from_session(&client.session),
        &client.world, &client.chat, sender.clone(), None, online);
    for (departure, arrival, system) in [(from, to, origin), (to, from, destination)] {
        approach_station(&client.world, system, departure, hull, APPROACH_CLEARANCE).await;
        let args = [Value::Int(departure), Value::Int(arrival), Value::Int(hull)];
        let kwargs = Value::None;
        crate::services::dispatch(&mut client, &Call { request: None, service: "beyonce", method: "CmdStargateJump", args: &args, kwargs: &kwargs, bound: true, bind_params: None }).await.unwrap();
    }
    assert_eq!(ship_adaption::full_snapshot(&db, owner.character).await.unwrap().missions[0].progress, 0, "unconsumed journal facts must not mutate the task");
    let keys = crate::dao::progress::pending_for_character(&db, registration.consumer_key, owner.character, 10, &[registration.consumer_key]).await.unwrap();
    assert_eq!(keys.len(), 2, "each actual committed jump creates one durable receipt");
    crate::progress::drain(db.clone(), client.world.clone(), infinity_storage::jobs::Job {
        id: crate::progress::DRAIN_KIND.into(), kind: crate::progress::DRAIN_KIND.into(),
        due_at: infinity_core::time::filetime_now(), payload: "{}".into(),
    }).await.unwrap();
    let ready = ship_adaption::full_snapshot(&db, owner.character).await.unwrap();
    assert_eq!(ready.missions[0].progress, 2);
    assert!(!ready.missions[0].completed);
    for key in &keys { assert!(matches!(crate::dao::progress::delivery(&db, key).await.unwrap(), crate::dao::progress::DeliveryState::Applied)); }
    // Replay the real drain, not a fabricated event, and observe durable progress.
    crate::progress::drain(db.clone(), client.world.clone(), infinity_storage::jobs::Job {
        id: crate::progress::DRAIN_KIND.into(), kind: crate::progress::DRAIN_KIND.into(),
        due_at: infinity_core::time::filetime_now(), payload: "{}".into(),
    }).await.unwrap();
    assert_eq!(ship_adaption::full_snapshot(&db, owner.character).await.unwrap(), ready);
    let baseline = Fit::load(&db, fixture.sde.clone(), owner.character, hull).await.unwrap();
    assert!(baseline.dogma.source_type(Key::Adaption(skill)).is_none(), "material bonus belongs only to the other hull");
    crate::services::combat::groups_health::set_damage(&client, origin, hull, owner.character, [true; 3], 0.25).await.unwrap();
    let before = client.world.with(origin, move |system| system.ship_condition(hull)).await.flatten().unwrap();
    while notices.try_recv().is_ok() {}
    rpc(&mut client, &fixture.host, "call_unlock_node", &[Value::Int(3), Value::List(vec![])]).await.unwrap();
    assert_eq!(notices.recv().await.unwrap().0, "OnUserResponsed");
    assert_eq!(notices.recv().await.unwrap().0, "OnTreeResponsed");
    assert_eq!(notices.recv().await.unwrap().0, "OnMissionResponsed");
    let cold = Fit::load(&db, fixture.sde.clone(), owner.character, hull).await.unwrap();
    let expected = cold.dogma.value(Key::Ship, attribute);
    assert_ne!(expected, baseline.dogma.value(Key::Ship, attribute));
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let actual = client.world.with(origin, move |system| system.with_combat_fit(hull, |fit, _, _| fit.dogma.value(Key::Ship, attribute))).await.flatten();
            if actual == Some(expected) { break; }
            assert!(client.world.after(origin, 100).await);
        }
    }).await.expect("committed source must reach the real resident Fit");
    let after = client.world.with(origin, move |system| system.ship_condition(hull)).await.flatten().unwrap();
    assert!((after.1 - before.1).abs() < 1e-8 && (after.2 - before.2).abs() < 1e-8, "absolute armor/hull damage survives source refresh");
    assert!(after.0 >= before.0, "refresh cannot discard shield charge");
    let capacity = cold.dogma.value(Key::Ship, infinity_core::consts::dogma::ATTR_SHIELD_CAPACITY);
    assert!(after.0 < capacity, "a partial shield must not be refilled by source refresh");
    let saved = ship_adaption::full_snapshot(&db, owner.character).await.unwrap();
    assert!(saved.missions[0].completed && !saved.missions[0].active);
    rpc(&mut client, &fixture.host, "fetch_tree_data", &[Value::Int(1)]).await.unwrap();
    let reloaded = Fit::load(&db, fixture.sde.clone(), owner.character, hull).await.unwrap();
    assert_eq!(reloaded.dogma.value(Key::Ship, attribute), expected);
    let online = infinity_core::session::OnlineSession::from_session(&client.session).unwrap();
    assert!(crate::services::presence::offline_generation(&infinity_service::identity::Identity::from_session(&client.session),
        &client.world, &client.chat, Some(online.session_id)));
    client.world.remove_ball(origin, hull).await;
    crate::services::tests::fixture::cleanup(&db, owner).await.unwrap();
}
