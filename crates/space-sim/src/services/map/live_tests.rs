//! Connected map, wallet recipient and station preflight player flows.
//! Uses existing presence, owner and standing fixtures; optional captures retain
//! production dispatch bytes rather than manufacturing protocol responses.
use crate::{db::Db, services::tests::{self, fixture}};
use infinity_service::{call::{Call, CallError, CallResult}, values::{keyval, value_field}};
use marshal::Value;
use serde_json::json;
#[path = "../tests/organization_capture.rs"]
mod capture;

const EXACT: &str = "services::map::live_tests::online_overlays_wallet_locations_and_station_admission";

async fn rpc(client: &mut crate::client::Client, id: &str, service: &str, method: &str, args: &[Value]) -> CallResult {
    let call = Call { request: None, service, method, args, kwargs: &Value::None, bound: false, bind_params: None };
    let response = crate::services::dispatch(client, &call).await;
    let wire_value = match &response {
        Ok(value) => value.clone(),
        Err(CallError::User { msg, dict }) => Value::tuple([Value::str(msg), Value::dict(dict.clone())]),
        Err(error) => panic!("unexpected dispatch error: {error:?}"),
    };
    capture::record(EXACT, id, &wire_value, json!({"charid":client.session.int("charid"),"corpid":client.session.int("corpid"),"stationid":client.session.int("stationid")}),
        json!({"service":service,"method":method,"request_hex":infinity_core::hash::hex_bytes(&marshal::dumps(&Value::tuple([Value::tuple(args.iter().cloned()), Value::None]))),"is_error":response.is_err()}), None);
    response
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn online_overlays_wallet_locations_and_station_admission() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let pilots = [fixture::create(&db).await.unwrap(), fixture::create(&db).await.unwrap()];
    let (mut client, _peer) = tests::client(db.clone(), pilots[0].character).await;
    let station = client.sde.map.stations().find(|station| station.solar_system_id.is_some_and(|id| client.sde.map.is_public_system(id))).unwrap().station_id;
    let system = client.sde.map.station(station).unwrap().solar_system_id.unwrap();
    let corporation = fixture::create_corporation(&db, pilots[0].character, station).await.unwrap();
    let world = client.world.clone();
    let (other_tx, _other_rx) = tokio::sync::mpsc::unbounded_channel();
    world.register_pilot(pilots[0].character, client.notify_tx.clone());
    world.register_pilot(pilots[1].character, other_tx);
    client.session.apply(vec![("corpid", Value::Int(corporation)), ("solarsystemid2", Value::Int(system)), ("stationid", Value::Int(station))]);
    let result = crate::tests::catch_scenario(async {
        for (index, pilot) in pilots.iter().enumerate() {
            let mut session = infinity_core::session::OnlineSession::from_session(&client.session).unwrap();
            session.character_id = pilot.character;
            session.station_id = (index == 0).then_some(station);
            world.set_online_session(pilot.character, Some(session));
        }
        let stats = rpc(&mut client, "online", "machoNet", "GetClusterGameStatisticsForClient", &[Value::str("EVE"), Value::tuple([Value::Dict(vec![]), Value::Dict(vec![]), Value::Int(0)])]).await.unwrap();
        let key = Value::Int(system - infinity_core::consts::KNOWN_SPACE_SYSTEM_START);
        assert_eq!(stats, Value::tuple([Value::Dict(vec![(key.clone(), Value::Int(2))]), Value::Dict(vec![(key, Value::Int(1))]), Value::Int(1)]));
        let members = rpc(&mut client, "corporation", "map", "GetMyExtraMapInfo", &[]).await.unwrap();
        assert_eq!(members, Value::list(pilots.iter().map(|pilot| keyval([("characterID", Value::Int(pilot.character)), ("locationID", Value::Int(system))]))));
        let npc = client.sde.npc_corporations.iter().next().unwrap().corporation_id;
        client.session.apply(vec![("corpid", Value::Int(npc))]);
        assert_eq!(rpc(&mut client, "npc-corporation", "map", "GetMyExtraMapInfo", &[]).await.unwrap(), Value::list([]));
        client.session.apply(vec![("corpid", Value::Int(corporation))]);
        let agent = client.sde.characters.npc_characters().find(|row| row.is_agent && !row.deleted && row.corporation_id.and_then(|id| client.sde.npc_corporations.get(id)).is_some_and(|corp| !corp.faction_id.is_some_and(|faction| infinity_core::consts::STANDING_SKILL_EXEMPT_FACTIONS.contains(&faction)))).unwrap().character_id;
        infinity_storage::dao::characters::standings::set(&db, pilots[0].character, agent, 2.5).await.unwrap();
        // inventorycommon.const.typeConnections; the client applies this bonus
        // after multiplying rank by ten, so the RPC must not apply it twice.
        infinity_storage::dao::skills::training::set_level(&db, pilots[0].character, 3359, 5, 0).await.unwrap();
        let agents = rpc(&mut client, "agents", "map", "GetMyExtraMapInfoAgents", &[]).await.unwrap();
        assert_eq!(value_field(&agents, "header"), Some(&Value::list([Value::str("fromID"), Value::str("rank")])));
        let rows = value_field(&agents, "lines").unwrap().items().unwrap();
        assert!(rows.iter().any(|row| row.items() == Some(&[Value::Int(agent), Value::Float(0.25)][..])));
        assert_eq!(rpc(&mut client, "no-fleet-beacons", "map", "GetBeaconCount", &[]).await.unwrap(), Value::Dict(vec![]));
        let names = infinity_storage::dao::characters::lookup::search(&db, "atomicity-", false).await.unwrap();
        let name = &names.iter().find(|row| row.id == pilots[0].character).unwrap().name;
        let owners = rpc(&mut client, "wallet-character", "lookupSvc", "LookupNoneNPCAccountOwners", &[Value::unicode(name), Value::Int(1)]).await.unwrap();
        assert_eq!(owners.items().unwrap().len(), 1);
        assert_eq!(value_field(&owners.items().unwrap()[0], "ownerID"), Some(&Value::Int(pilots[0].character)));
        let owners = rpc(&mut client, "wallet-corporation", "lookupSvc", "LookupNoneNPCAccountOwners", &[Value::unicode(format!("fixture-corporation-{}", pilots[0].character)), Value::Int(0)]).await.unwrap();
        assert!(owners.items().unwrap().iter().any(|row| value_field(row, "ownerID") == Some(&Value::Int(corporation))));
        let npc_name = client.sde.npc_corporations.get(npc).unwrap().name.clone().unwrap();
        assert_eq!(rpc(&mut client, "wallet-npc-excluded", "lookupSvc", "LookupNoneNPCAccountOwners", &[Value::unicode(npc_name), Value::Int(1)]).await.unwrap(), Value::list([]));
        for (id, group) in [(system, infinity_core::consts::GROUP_SOLAR_SYSTEM), (station, infinity_core::consts::GROUP_STATION)] {
            let name = client.sde.map.names().find(|(candidate, _)| *candidate == id).unwrap().1.to_owned();
            let locations = rpc(&mut client, &format!("location-{group}"), "lookupSvc", "LookupKnownLocationsByGroup", &[Value::Int(group), Value::unicode(name)]).await.unwrap();
            assert!(locations.items().unwrap().iter().any(|row| value_field(row, "itemID") == Some(&Value::Int(id)) && value_field(row, "groupID") == Some(&Value::Int(group)) && value_field(row, "typeID").is_some() && value_field(row, "itemName").is_some()));
        }
        // Choose a real loaded restriction rather than editing static rows.
        let (restricted, from, service, required) = client.sde.map.stations().find_map(|station| {
            let faction = station.solar_system_id.and_then(|id| client.sde.map.system(id)).and_then(|system| system.faction_id);
            [station.owner_id, faction].into_iter().flatten().find_map(|from| {
                [5, 10, 13, 17, 21, 24, 25].into_iter().find_map(|service| client.sde.map.required_station_standing(from, service).filter(|value| *value > -10.0 && *value <= 10.0).map(|value| (station.station_id, from, service, value)))
            })
        }).expect("loaded station standing restriction");
        client.session.apply(vec![("stationid", Value::Int(restricted))]);
        let data = client.sde.map.station(restricted).unwrap();
        let faction = data.solar_system_id.and_then(|id| client.sde.map.system(id)).and_then(|system| system.faction_id);
        for owner in [data.owner_id, faction].into_iter().flatten() { infinity_storage::dao::characters::standings::set(&db, pilots[0].character, owner, 10.0).await.unwrap(); }
        assert_eq!(rpc(&mut client, "station-allowed", "corpStationMgr", "DoStandingCheckForStationService", &[Value::Int(i64::from(service))]).await.unwrap(), Value::None);
        infinity_storage::dao::characters::standings::set(&db, pilots[0].character, from, -10.0).await.unwrap();
        let refused = rpc(&mut client, "station-refused", "corpStationMgr", "DoStandingCheckForStationService", &[Value::Int(i64::from(service))]).await.unwrap_err();
        let CallError::User { msg, dict } = refused else { panic!("standing UserError") };
        assert_eq!(msg, infinity_core::messages::clones::MSG_STANDINGS_RESTRICTION_GENERIC);
        let params = Value::dict(dict);
        assert_eq!(params.get("from_id"), Some(&Value::Int(from)));
        assert_eq!(params.get("to_id"), Some(&Value::Int(pilots[0].character)));
        assert_eq!(params.get("current_standing"), Some(&Value::Float(-10.0)));
        assert!(params.get("required_standing").and_then(Value::as_float).is_some_and(|value| (value - required).abs() < 0.01));
        assert_eq!(rpc(&mut client, "station-unrestricted", "corpStationMgr", "DoStandingCheckForStationService", &[Value::Int(1)]).await.unwrap(), Value::None);
        client.session.apply(vec![("stationid", Value::None)]);
        assert!(matches!(rpc(&mut client, "station-undocked", "corpStationMgr", "DoStandingCheckForStationService", &[Value::Int(i64::from(service))]).await, Err(CallError::User { msg, .. }) if msg == infinity_core::messages::MSG_NOT_AT_STATION));
        fixture::organization_content(&db, &client.sde, &world).await;
        let pin = crate::lua::content_policy("corporation_standings").unwrap();
        let joined = infinity_core::time::filetime_now() - pin.corporation_standings().unwrap().minimum_membership_ticks - 1;
        let owner = pilots[0].character;
        assert!(db.transaction(|tx, _: &mut ()| Box::pin(async move {
            infinity_storage::dao::corporations::registry::set_corp(tx, owner, corporation, [0; 4], joined).await
        }), |changed, ()| async move { Ok(changed) }).await.unwrap());
        let (office_station, office_owners) = client.sde.map.stations().find_map(|station| {
            let faction = station.solar_system_id.and_then(|id| client.sde.map.system(id)).and_then(|system| system.faction_id);
            let owners: Vec<_> = [station.owner_id, faction].into_iter().flatten().filter(|owner| client.sde.map.required_station_standing(*owner, 23).is_some()).collect();
            owners.iter().any(|owner| client.sde.map.required_station_standing(*owner, 23).is_some_and(|value| value > -10.0)).then_some((station.station_id, owners))
        }).expect("station with real office-rental restriction");
        client.session.apply(vec![("stationid", Value::Int(office_station))]);
        for owner in &office_owners { infinity_storage::dao::characters::standings::set(&db, pilots[0].character, *owner, -10.0).await.unwrap(); }
        let refused = rpc(&mut client, "office-refused", "corpStationMgr", "DoStandingCheckForStationService", &[Value::Int(23)]).await.unwrap_err();
        let CallError::User { msg, dict } = refused else { panic!("corporation standing UserError") };
        assert_eq!(msg, infinity_core::messages::clones::MSG_STANDINGS_RESTRICTION_CORPORATION_GENERIC);
        assert_eq!(Value::dict(dict).get("to_id"), Some(&Value::Int(corporation)));
        for owner in &office_owners { infinity_storage::dao::characters::standings::set(&db, pilots[0].character, *owner, 10.0).await.unwrap(); }
        assert_eq!(rpc(&mut client, "office-allowed", "corpStationMgr", "DoStandingCheckForStationService", &[Value::Int(23)]).await.unwrap(), Value::None);
    }).await;
    for pilot in pilots { world.unregister_pilot_generation(pilot.character, None); }
    fixture::cleanup_corporation(&db, corporation, &pilots.iter().map(|pilot| pilot.character).collect::<Vec<_>>(), 0).await.unwrap();
    for pilot in pilots { fixture::cleanup(&db, pilot).await.unwrap(); }
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
