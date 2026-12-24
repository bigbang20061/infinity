use super::*;
use crate::services::{self}; use infinity_service::call::CallError;

fn call<'a>(service: &'a str, method: &'a str, args: &'a [Value], kwargs: &'a Value) -> Call<'a> {
    Call { request: None, service, method, args, kwargs, bound: false, bind_params: None }
}

fn wire(value: Value) -> Value { marshal::loads(&marshal::dumps(&value)).unwrap() }

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn native_warzones_flip_adjacency_and_notifications() {
    use crate::services::facwar::{self, occupation, operations};
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture = services::tests::fixture::create(&db).await.unwrap();
    let (mut client, _peer) = services::tests::client(db.clone(), fixture.character).await;
    facwar::seed(&db, &client.sde).await.unwrap();
    let saved = occupation::snapshot(&db).await.unwrap();
    assert_eq!(saved.len(), 159);
    let system = client.sde.facwar.warzones().flat_map(|z| z.systems.iter()).copied()
        .find(|id| client.sde.map.jumps(*id).iter().any(|other| saved.contains_key(other))).unwrap();
    let original = saved[&system].clone();
    let restore = original.clone();
    let result = crate::tests::catch_scenario(async {
        let kwargs = Value::Dict(vec![]);
        let home = client.sde.factions.get(infinity_core::consts::FACTION_CALDARI).unwrap().solar_system_id.unwrap();
        let station = client.sde.map.stations().find(|station| station.solar_system_id.is_some_and(|id| client.sde.map.system(id).is_some())).unwrap();
        let (station_id, docked_system) = (station.station_id, station.solar_system_id.unwrap());
        for (selected, station) in [(Value::Int(home), Value::None), (Value::Int(docked_system), Value::Int(station_id)), (Value::None, Value::None)] {
            client.session.apply(vec![("solarsystemid2", selected.clone()), ("stationid", station)]);
            let expected = selected.as_int().and_then(|id| saved.get(&id)).map(occupation::victory).unwrap_or(Value::None);
            let request = call("fwVictoryPointMgr", "GetLocalVictoryPointState", &[], &kwargs);
            let actual = services::dispatch(&mut client, &request).await;
            services::tests::capture_call(&request, &actual);
            assert_eq!(wire(actual.unwrap()), wire(Value::tuple([selected, expected])));
        }
        let hq = wire(services::dispatch(&mut client, &call("fwWarzoneSolarsystem", "GetHQSystemIDs", &[], &kwargs)).await.unwrap());
        let Value::Dict(entries) = hq else { panic!("expected HQ mapping") };
        assert_eq!(entries.len(), 6);
        for faction in infinity_core::consts::WARFARE_FACTIONS {
            let home = client.sde.factions.get(faction).unwrap().solar_system_id.unwrap();
            assert!(client.sde.map.system(home).is_some());
            assert!(entries.contains(&(Value::Int(faction), Value::Int(home))));
        }
        for method in ["GetAllWarzonesOccupationStates", "GetAllWarzonesOccupationStatesUncached"] {
            let request = call("fwWarzoneSolarsystem", method, &[], &kwargs);
            let actual = services::dispatch(&mut client, &request).await;
            services::tests::capture_call(&request, &actual);
            assert_eq!(wire(actual.unwrap()), wire(occupation::all(&client.sde, &saved)));
        }
        let request = call("fwVictoryPointMgr", "GetAllVictoryPointStates", &[], &kwargs);
        let actual = services::dispatch(&mut client, &request).await;
        services::tests::capture_call(&request, &actual);
        let Value::Dict(points) = actual.unwrap() else { panic!("VP dict") };
        assert_eq!(points.len(), 159);
        let args = [Value::Int(infinity_core::consts::FACTION_CALDARI)];
        for (service, method) in [("shipCasterLandingPadMgr", "GetFactionLandingPads"), ("shipCasterLandingPadMgr", "GetAllLandingPads"), ("shipCasterLauncherMgr", "GetFactionsWithShipcaster")] {
            let arguments = if method == "GetFactionLandingPads" { &args[..] } else { &[][..] };
            assert_eq!(wire(services::dispatch(&mut client, &call(service, method, arguments, &kwargs)).await.unwrap()), Value::list([]));
        }
        let zone = services::dispatch(&mut client, &call("map", "GetFacWarZoneInfo", &args, &kwargs)).await.unwrap();
        assert_eq!(infinity_service::values::value_field(&zone, "maxWarZonePoints"), Some(&Value::Int(6 * 89)));
        for method in ["GetStats_Character", "GetStats_Corp", "GetStats_Alliance"] {
            let Value::Dict(fields) = services::dispatch(&mut client, &call("facWarMgr", method, &[], &kwargs)).await.unwrap() else { panic!("statistics") };
            assert_eq!(fields.len(), 6);
            assert!(fields.iter().all(|(_,v)| v.as_int() == Some(0)));
        }
        let stats = services::dispatch(&mut client, &call("facWarMgr", "GetStats_TopAndAllKillsAndVPs", &[], &kwargs)).await.unwrap();
        let Value::Tuple(sides) = stats else { panic!("stats pair") };
        assert_eq!(sides.len(), 2);
        for side in sides {
            let Value::Dict(groups) = side else { panic!("groups") };
            assert_eq!(groups.len(), 3);
            for group in [infinity_core::consts::GROUP_CHARACTER,infinity_core::consts::GROUP_CORPORATION,infinity_core::consts::GROUP_ALLIANCE] {
                let Value::Dict(fields) = &groups.iter().find(|(k,_)| k.as_int() == Some(group)).unwrap().1 else { panic!("counters") };
                assert_eq!(fields.len(), 6);
                for key in ["killsY","killsLW","killsTotal","vpY","vpLW","vpTotal"] { assert!(fields.contains(&(Value::str(key),Value::Int(0)))); }
            }
        }
        let (tx, mut notices) = tokio::sync::mpsc::unbounded_channel();
        client.world.register_pilot(fixture.character, tx);
        let mut next = original.clone();
        let zone = client.sde.facwar.warzone(system).unwrap();
        next.occupier_id = *zone.factions.iter().find(|&&f| f != original.occupier_id).unwrap();
        next.date_taken = Some(infinity_core::time::filetime_now());
        next.vp_score = next.vp_threshold;
        operations::update(&db, &client.world, &original, next.clone()).await.unwrap();
        let after = occupation::snapshot(&db).await.unwrap();
        assert_eq!(after[&system].occupier_id, next.occupier_id);
        let mut seen = Vec::new();
        while let Ok(notice) = notices.try_recv() {
            if matches!(notice.0.as_str(), "OnWarzoneOccupationStateUpdated" | "OnVictoryPointStateUpdated") {
                services::tests::capture_notice(&notice.0, &notice.1);
            }
            seen.push(notice);
        }
        assert!(!seen.is_empty(), "committed flip must publish occupation and VP notices");
        for &id in after.keys() {
            let old = occupation::occupation(&client.sde, &saved, id);
            let new = occupation::occupation(&client.sde, &after, id);
            if old != new { assert!(seen.contains(&("OnWarzoneOccupationStateUpdated".into(), vec![Value::Int(id), new]))); }
        }
        assert!(seen.contains(&("OnVictoryPointStateUpdated".into(), vec![Value::Int(system), occupation::victory(&next)])));
        facwar::seed(&db, &client.sde).await.unwrap();
        assert_eq!(occupation::snapshot(&db).await.unwrap()[&system].occupier_id, next.occupier_id);
        client.session.apply(vec![("solarsystemid2",Value::Int(system))]);
        let request = call("fwVictoryPointMgr", "GetLocalVictoryPointState", &[], &kwargs);
        let actual = services::dispatch(&mut client, &request).await;
        services::tests::capture_call(&request, &actual);
        assert_eq!(actual.unwrap(), Value::tuple([Value::Int(system),occupation::victory(&next)]));
        assert!(dispatch(&client, &call("other", "GetLocalVictoryPointState", &[], &kwargs)).await.is_none());
        assert!(dispatch(&client, &call("fwVictoryPointMgr", "unknown", &[], &kwargs)).await.is_none());
        assert!(matches!(services::dispatch(&mut client, &call("fwCharacterEnlistmentMgr", "CreateMyDirectEnlistment", &args, &kwargs)).await, Err(CallError::User { .. })));
        assert_eq!(services::dispatch(&mut client, &call("fwVictoryPointMgr", "unknown", &[], &kwargs)).await.unwrap(), Value::None);
        assert_eq!(services::dispatch(&mut client, &call("unknownFactionService", "unknown", &[], &kwargs)).await.unwrap(), Value::None);
    }).await;
    let current = infinity_storage::dao::facwar::systems::get(&db, system).await.unwrap().unwrap();
    operations::update(&db, &client.world, &current, restore).await.unwrap();
    services::tests::fixture::cleanup(&db, fixture).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
