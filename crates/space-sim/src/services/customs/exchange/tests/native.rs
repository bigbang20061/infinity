//! Durable POCO broker, stale quotation and committed pilot notifications.
use super::*;
use crate::{db::Db, services::{self, tests::{self as harness, fixture}}};
use infinity_core::consts::{FLAG_HANGAR, ROLE_STATION_MANAGER};
use infinity_service::values::keyval;
use infinity_storage::dao::{items::{creation, transfers, loading::{load_items, ItemQuery}},
    planetary::{save, network, Network, Pin}, wallets::characters as cash};

async fn rpc(c: &mut Client, binding: &Value, method: &str, args: &[Value]) -> CallResult {
    let service = if method == "ImportExportWithPlanet" { services::inventory::INVENTORY }
        else { "planetOrbitalRegistryBroker" };
    let call = Call { request: None, service, method, args, bound: true,
        bind_params: Some(binding), kwargs: &Value::None };
    let result = Box::pin(services::dispatch(c, &call)).await;
    harness::capture_call(&call, &result);
    result
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn poco_native_exchange() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let system = 30_000_142;
    let hull = sde.types.iter().find(|v| v.name.as_deref() == Some("Epithal") && v.published == Some(true)).unwrap().type_id;
    let f = fixture::create_ship(&db, hull, fixture::ShipLocation::Space { system }, &[]).await.unwrap();
    let owner = f.character;
    let corp = fixture::create_corporation(&db, owner, 60_003_760).await.unwrap();
    let (mut c, _peer) = harness::client_with_sde(db.clone(), owner, sde).await;
    let (sender, mut notices) = tokio::sync::mpsc::unbounded_channel();
    c.world.register_pilot(owner, sender);
    let root = creation::positioned(&db, customs::POCO, corp, system, [1.,2.,3.]).await.unwrap();
    // Dedicated synthetic orbit and pin IDs, never overwrite a seeded InterBus orbit.
    let planet = root;
    let pin = f.ship;
    let result = crate::tests::catch_scenario(async {
        fixture::assign_corporation(&db, owner, corp, ROLE_STATION_MANAGER).await.unwrap();
        c.login.user_id = f.account;
        c.session.apply(vec![("userid", Int(f.account)), ("shipid", Int(f.ship)), ("corpid", Int(corp)),
            ("solarsystemid", Int(system)), ("solarsystemid2", Int(system))]);
        let office = Office { item_id: root, planet_id: planet, system_id: system, owner_id: corp,
            type_id: customs::POCO, state: customs::ANCHORED, due: None, generation: 1,
            updated_at: filetime_now(), x: 1., y: 2., z: 3. };
        assert!(customs::insert(&db, &office).await.unwrap());
        let ty = super::super::super::MATERIALS[0];
        let port = *c.sde.planetary.pins.iter().filter(|(_,v)| v.group_id == infinity_sde::planetary::GROUP_SPACEPORT)
            .map(|(id,_)| id).min().unwrap();
        let node = Pin { pin_id: pin, type_id: port, contents: Goods::from([(ty,2)]), ..Default::default() };
        let colony = Network { owner, planet, time: filetime_now(), pins: BTreeMap::from([(pin,node)]), ..Default::default() };
        assert!(save::delta(&db, &Network::default(), &colony).await.unwrap());
        let stack = transfers::insert(&db, ty, owner, root, FLAG_HANGAR, 3).await.unwrap();
        let start = IskAmount::from_whole_isk(1_000_000).unwrap();
        cash::set(&db, owner, start).await.unwrap();
        println!("POCO_CONTEXT {owner} {system} {root} {planet} {pin} {stack} {ty}");
        let broker = Int(system);
        let inv = Value::tuple([Int(root)]);
        let id = [Int(root)];
        let settings = |rate| [Int(root), Int(19), keyval([("corporation", Float(rate)), ("alliance", Value::None),
            ("standingHorrible", Value::None), ("standingBad", Value::None), ("standingNeutral", Float(0.)),
            ("standingGood", Float(0.02)), ("standingHigh", Float(0.01))]), Float(0.), Value::Bool(false), Value::Bool(true), Value::None];
        let mut stale = Value::None;
        for rate in [0.03, 0.] {
            let args = settings(rate);
            assert_eq!(rpc(&mut c, &broker, "UpdateSettings", &args).await.unwrap(), Value::None);
            let reply = rpc(&mut c, &broker, "GetSettingsInfo", &id).await.unwrap();
            assert_eq!(reply, Value::tuple(args.into_iter().skip(1)));
            if rate > 0. { stale = rpc(&mut c, &broker, "GetTaxRate", &id).await.unwrap(); }
        }
        assert_eq!(stale, Float(0.13));
        let transfer = |quote| [Int(pin), Dict(vec![(Int(stack), Int(2))]), Dict(vec![(Int(i64::from(ty)), Int(1))]), quote];
        let failure = rpc(&mut c, &inv, "ImportExportWithPlanet", &transfer(stale)).await;
        assert!(matches!(failure, Err(CallError::User { msg, .. }) if msg == "TaxChanged"));
        assert!(notices.is_empty());
        assert_eq!(cash::balance(&db, owner).await.unwrap(), start);
        assert_eq!(load_items(&db, ItemQuery::Id(stack)).await.unwrap()[0].quantity, 3);
        assert_eq!(network::load(&db, owner, planet).await.unwrap().unwrap().pins[&pin].contents[&ty], 2);
        let fresh = rpc(&mut c, &broker, "GetTaxRate", &id).await.unwrap();
        assert_eq!(fresh, Float(0.10));
        assert_eq!(rpc(&mut c, &inv, "ImportExportWithPlanet", &transfer(fresh)).await.unwrap(), Value::None);
        let mut items = 0;
        let mut planets = 0;
        while let Ok((event, args)) = notices.try_recv() {
            match event.as_str() {
                "OnMajorPlanetStateUpdate" => { assert_eq!(args, [Int(planet)]); planets += 1; }
                "OnItemChange" => { assert_eq!(args.len(), 3); items += 1; }
                _ => continue,
            }
            harness::capture_notice(&event, &args);
        }
        assert_eq!((items, planets), (2, 1));
        assert_eq!(cash::balance(&db, owner).await.unwrap().wire_isk(), 760000.);
        assert_eq!(network::load(&db, owner, planet).await.unwrap().unwrap().pins[&pin].contents[&ty], 3);
        let stock = load_items(&db, ItemQuery::OwnerLocationFlag(owner, root, FLAG_HANGAR)).await.unwrap();
        assert_eq!(stock.iter().map(|v| v.quantity).sum::<i64>(), 2);
    }).await;
    c.world.unregister_pilot_generation(owner, None);
    if let Some(n) = network::load(&db, owner, planet).await.unwrap() {
        assert!(save::abandon(&db, &n).await.unwrap());
    }
    if let Some(o) = customs::get(&db, root).await.unwrap() {
        assert!(customs::remove(&db, &o).await.unwrap());
    }
    fixture::cleanup_corporation(&db, corp, &[owner], 0).await.unwrap();
    fixture::cleanup_ship(&db, Some(&c.world), f).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
