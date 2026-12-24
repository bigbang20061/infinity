//! Scan and install the same two-head program, then let the shared customs
//! transaction advance the extractor and a real basic processor.
use super::*;

fn temp(id: i64) -> Value { Value::tuple([Int(1), Int(id)]) }
fn route(id: i64) -> Value { Value::tuple([Int(2), Int(id)]) }

fn build(site: &Site, cc: i64, lat: f64, lon: f64, batch: i64, output: i64) -> Value {
    let create = |id, ty, offset| op(1, [temp(id), int(ty), Float(lat), Float(lon + offset)]);
    let input = |id| op(6, [route(id), Value::list([temp(2), temp(3)]), int(site.raw), Int(batch)]);
    Value::List(vec![
        create(1, site.ecu, 0.), create(2, site.port, 0.001), create(3, site.factory, 0.002),
        create(4, site.factory, 0.003), op(3, [temp(3), temp(4), Int(0)]),
        op(4, [temp(4), temp(3)]), op(2, [temp(4)]),
        op(3, [Int(cc), temp(2), Int(0)]), op(3, [temp(1), temp(2), Int(0)]),
        op(3, [temp(2), temp(3), Int(0)]), op(5, [temp(2), temp(3), Int(1)]),
        op(8, [temp(3), int(site.schematic)]),
        op(10, [temp(1), Int(0), Float(lat), Float(lon + 0.01)]),
        op(12, [temp(1), Int(0), Float(lat), Float(lon)]),
        op(10, [temp(1), Int(1), Float(lat), Float(lon)]), op(11, [temp(1), Int(1)]),
        op(10, [temp(1), Int(2), Float(lat), Float(lon + 0.03)]),
        op(13, [temp(1), int(site.raw), Float(0.02)]),
        op(6, [route(1), Value::list([temp(1), temp(2)]), int(site.raw), Int(1)]),
        input(2), op(7, [route(2)]), input(3),
        op(6, [route(4), Value::list([temp(3), temp(2)]), int(site.product), Int(output)]),
    ])
}

async fn diagnostics(c: &mut Client, site: &Site, owner: i64) {
    let id = Int(site.planet.id);
    let me = Int(owner);
    let synced = "GMGetSynchedServerState";
    let denied = |result: CallResult| {
        let Err(CallError::User { msg, dict }) = result else { panic!("expected policy refusal") };
        assert_eq!(msg, infinity_core::messages::MSG_CUSTOM_NOTIFY);
        assert_eq!(dict, vec![("notify".to_owned(), Value::unicode(ACCESS_DENIED))]);
    };
    denied(site.rpc(c, synced, std::slice::from_ref(&me)).await);
    c.login.role = ROLE_GML;
    let reply = site.rpc(c, synced, &[me]).await.unwrap();
    assert_eq!(value_field(&wire::seq(&reply).unwrap()[1], "level").and_then(Value::as_int), Some(5));
    let report = site.rpc(c, "GMGetLocalDistributionReport", &[id, Value::tuple([Float(1.), Float(1.)])]).await.unwrap();
    assert!(value_field(&report, "deplete").is_some());
    for layer in ["base", "current", "player", "depletion"] {
        let resource = site.rpc(c, "GMGetCompleteResource", &[int(site.raw), Value::unicode(layer)]).await.unwrap();
        assert!(matches!(value_field(&resource, "data"), Some(Value::Bytes(v)) if v.len() == 3600));
    }
    for method in ["GMForceInstallProgram", "GMConvertCommandCenter", "GMAddCommodity", "GMRunDepletionSim", "GMCreateNuggetLayer"] {
        denied(site.rpc(c, method, &[]).await);
    }
    c.login.role = 0;
}

pub(super) async fn run(c: &mut Client, site: &Site, cc: i64, program: &mut Option<i64>) -> i64 {
    let owner = Identity::from_session(&c.session).char_id;
    let planet = site.planet.id;
    let raw = site.raw;
    let product = site.product;
    let recipe = &c.sde.planetary.schematics[&site.schematic];
    let (batch, output) = (recipe.inputs[&raw], recipe.outputs[&product]);
    let info = keyval([("resourceTypeID", int(raw)), ("numBands", Int(1))]);
    let scan = site.rpc(c, "GetResourceData", &[info]).await.unwrap();
    assert_eq!(value_field(&scan, "numBands").and_then(Value::as_int), Some(30));
    let base = resources::generate(planet, raw, 0, &[]).unwrap();
    let Some(Value::Bytes(bytes)) = value_field(&scan, "data") else { panic!("no SH") };
    assert_eq!(*bytes, base.bytes(30).unwrap());
    let (lat, lon) = (1..16).flat_map(|i| (1..32).map(move |j| (i as f64 * 0.19, j as f64 * 0.19)))
        .max_by_key(|&(a,b)| base.sample(a,b) as i64).unwrap();
    let heads = Value::list([Value::tuple([Int(0), Float(lat), Float(lon)]),
        Value::tuple([Int(2), Float(lat), Float(lon + 0.03)])]);
    let before = site.graph(c).await;
    let quote = site.rpc(c, "GetProgramResultInfo", &[temp(1), int(raw), heads, Float(0.02)]).await.unwrap();
    assert_eq!(site.graph(c).await, before);
    site.rpc(c, "UserUpdateNetwork", &[build(site, cc, lat, lon, batch, output)]).await.unwrap();
    let graph = site.graph(c).await;
    let ecu = graph.pins.values().find(|p| p.type_id == site.ecu).unwrap();
    let port = graph.pins.values().find(|p| p.type_id == site.port).unwrap().pin_id;
    let g = ecu.program.unwrap();
    *program = Some(g.program_id);
    assert_eq!((graph.pins.len(), graph.links.len(), graph.routes.len()), (4, 3, 3));
    assert_eq!(wire::seq(&quote).unwrap().iter().map(|v| v.as_int().unwrap()).collect::<Vec<_>>(),
        [g.qty_per_cycle, g.cycle_time, (g.expiry_time - g.install_time) / g.cycle_time]);
    assert!(g.qty_per_cycle > 0);
    let extractors = site.rpc(c, "GetExtractorsForPlanet", &[Int(planet)]).await.unwrap();
    assert!(!wire::seq(&extractors).unwrap().is_empty());
    diagnostics(c, site, owner).await;

    // Catch up four ECU cycles. The fifth event is exactly on the excluded boundary.
    let end = g.install_time + 5 * g.cycle_time;
    let sde = c.sde.clone();
    let result: ResultOf<()> = c.db.transaction(move |tx, _: &mut ()| {
        let sde = sde.clone();
        Box::pin(async move {
            let mut state = surface::load_and_advance(tx, &sde, owner, planet, end).await?;
            assert!(state.spaceport_snapshot(cc).is_err());
            let mined = state.current.pins.values().find(|p| p.schematic_id.is_some()).unwrap();
            assert_eq!(mined.contents.get(&raw), Some(&4));
            assert!(state.apply_spaceport_delta(port, &Goods::new(), &Goods::from([(product, 1)])).is_err());
            state.apply_spaceport_delta(port, &Goods::from([(raw, batch - 4)]), &Goods::new())?;
            state.persist_delta(tx).await?;
            let mut state = surface::load_and_advance(tx, &sde, owner, planet, end + FILETIME_HOUR).await?;
            let (stock, limit, used) = state.spaceport_snapshot(port)?;
            assert!(used > 0 && used < limit);
            assert_eq!(stock[&product], output);
            state.apply_spaceport_delta(port, &Goods::from([(product, 2)]), &Goods::from([(product, 1)]))?;
            state.persist_delta(tx).await
        })
    }, |(), ()| async { Ok(()) }).await;
    result.unwrap();
    let graph = site.graph(c).await;
    assert_eq!(graph.pins[&port].contents[&product], output + 1);
    assert_eq!(graph.pins[&ecu.pin_id].program, Some(g));
    site.rpc(c, "GetPlanetInfo", &[]).await.unwrap();
    port
}
