//! A piloted hull, real SDE recipe and durable planetMgr calls. Optional marshal
//! evidence uses services/tests' INFINITY_FW_NATIVE_CAPTURE, not the native renderer.
use super::*;
use crate::{db::Db, services::tests::{self as harness, fixture}, space::planetary_launch};
use infinity_core::isk::IskAmount;
use infinity_service::values::value_field;
use infinity_storage::dao::{items::loading::{load_items, ItemQuery}, skills::training, wallets::characters as cash};
use marshal::Value::{Float, Int};

mod production;
mod shipping;

struct Site {
    planet: Planet,
    cc: i32,
    ecu: i32,
    port: i32,
    factory: i32,
    schematic: i32,
    raw: i32,
    product: i32,
}

impl Site {
    fn select(sde: &Sde) -> Self {
        let data = &sde.planetary;
        let planet = sde.map.celestials(30_000_142).filter_map(|v| wire::planet(sde, v.item_id).ok())
            .filter(|p| data.resources.contains_key(&p.ty)).min_by_key(|p| p.id).unwrap();
        let facility = |group| data.pins.iter().filter_map(|(&ty, def)|
            (def.group_id == group && def.planet_type_id == planet.ty).then_some(ty)).min().unwrap();
        let (schematic, factory, raw, product) = data.schematics.iter().filter_map(|(&id, recipe)| {
            let (&raw, _) = recipe.inputs.first_key_value()?;
            if recipe.inputs.len() != 1 || !data.resources[&planet.ty].contains_key(&raw) { return None; }
            let factory = recipe.pins.iter().find(|ty| data.pins.get(*ty).is_some_and(|v| v.planet_type_id == planet.ty))?;
            Some((id, *factory, raw, *recipe.outputs.keys().next()?))
        }).min().expect("local P0 to P1 recipe");
        Self { planet, cc: facility(pi::GROUP_COMMAND_CENTER), ecu: facility(pi::GROUP_ECU),
            port: facility(pi::GROUP_SPACEPORT), factory, schematic, raw, product }
    }

    async fn rpc(&self, c: &mut Client, method: &str, args: &[Value]) -> CallResult {
        let bound = !matches!(method, "GetPlanetsForChar" | "GetMyLaunchesDetails" | "DeleteLaunch");
        let binding = Int(self.planet.id);
        let call = Call { request: None, service: "planetMgr", method, bound,
            bind_params: bound.then_some(&binding), args, kwargs: &Value::None };
        let result = Box::pin(dispatch(c, &call)).await.expect("planetMgr method");
        harness::capture_call(&call, &result);
        result
    }

    async fn graph(&self, c: &Client) -> Network {
        network::load(&c.db, Identity::from_session(&c.session).char_id, self.planet.id).await.unwrap().unwrap()
    }
}

fn op(code: i64, args: impl IntoIterator<Item = Value>) -> Value {
    Value::tuple([Int(code), Value::tuple(args)])
}

async fn prepare(c: &mut Client, f: &fixture::ShipFixture, site: &Site, hull: i32) {
    let system = site.planet.system;
    c.login.user_id = f.account;
    c.session.apply(vec![("userid", Int(f.account)), ("shipid", Int(f.ship)), ("corpid", Int(1)),
        ("solarsystemid", Int(system)), ("solarsystemid2", Int(system))]);
    let types = [hull, site.cc, site.ecu, site.factory, site.port, 2505, 13279, 2406, 2403];
    let mut skills = fixture::skills::fixture_skills(&c.sde, &types).unwrap().into_iter()
        .map(|(ty, level, sp)| (ty, (Some(level), sp))).collect::<BTreeMap<_, _>>();
    for ty in [2505, 13279, 2406, 2403] {
        let rank = c.sde.types.attribute(ty, dogma::ATTR_SKILL_TIME_CONSTANT).unwrap();
        skills.insert(ty, (Some(5), (rank * 256_000.) as i64));
    }
    training::write_skills(&c.db, f.character, &skills).await.unwrap();
    cash::set(&c.db, f.character, IskAmount::from_whole_isk(100_000_000).unwrap()).await.unwrap();
    Box::pin(fixture::travel::admit_fixture_ship(&c.db, &c.world, system, f.character, f.ship, true)).await;
}

async fn deploy(c: &mut Client, f: &fixture::ShipFixture, site: &Site) -> i64 {
    for (index, &item) in f.items.iter().enumerate() {
        let create = op(1, [Int(item), int(site.cc), Float(1.), Float(1.)]);
        if index == 0 {
            let bad = Value::List(vec![create.clone(), op(9, [Int(item), Int(5)]), op(3, [Int(item), Int(item), Int(0)])]);
            assert!(matches!(site.rpc(c, "UserUpdateNetwork", &[bad]).await, Err(CallError::User { msg, .. }) if msg == MSG_CANNOT_LINK_PINS_TO_THEMSELVES));
            assert!(network::colonies(&c.db, f.character).await.unwrap().is_empty());
        }
        let before = cash::balance(&c.db, f.character).await.unwrap();
        let stream = Value::List(vec![create, op(9, [Int(item), Int(5)])]);
        let reply = site.rpc(c, "UserUpdateNetwork", &[stream]).await.unwrap();
        assert_eq!(value_field(&reply, "level").and_then(Value::as_int), Some(5));
        let graph = site.graph(c).await;
        let cc = graph.pins.values().find(|pin| pin.is_cc).unwrap().pin_id;
        assert_ne!(cc, item);
        assert_eq!(before.wire_isk() - cash::balance(&c.db, f.character).await.unwrap().wire_isk(), 6_310_000.);
        let left = load_items(&c.db, ItemQuery::IdAt(item, f.ship)).await.unwrap();
        assert_eq!(left.iter().map(|v| v.quantity).sum::<i64>(), i64::from(index != 2));
        if index == 2 { return cc; }
        site.rpc(c, "UserAbandonPlanet", &[]).await.unwrap();
        assert!(network::colonies(&c.db, f.character).await.unwrap().is_empty());
    }
    unreachable!()
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn piloted_colony_from_cargo_to_orbit() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let site = Site::select(&sde);
    let hull = sde.types.iter().find(|v| v.name.as_deref() == Some("Epithal") && v.published == Some(true)).unwrap().type_id;
    let specs = [FLAG_SPECIALIZED_COMMAND_CENTER_HOLD, FLAG_COLONY_RESOURCES_HOLD, FLAG_CARGO]
        .map(|flag_id| fixture::ShipItemSpec { type_id: site.cc, flag_id, quantity: if flag_id == FLAG_CARGO { 1 } else { 2 },
            singleton: false, online: false, attributes: &[] });
    let f = fixture::create_ship(&db, hull, fixture::ShipLocation::Space { system: site.planet.system }, &specs).await.unwrap();
    let (mut c, _peer) = harness::client_with_sde(db.clone(), f.character, sde).await;
    let mut program = None;
    let result = crate::tests::catch_scenario(async {
        Box::pin(prepare(&mut c, &f, &site, hull)).await;
        let cc = Box::pin(deploy(&mut c, &f, &site)).await;
        let port = Box::pin(production::run(&mut c, &site, cc, &mut program)).await;
        Box::pin(shipping::run(&mut c, &site, cc, port, program.unwrap())).await;
    }).await;
    shipping::cleanup(&db, f.character, site.planet.id, program).await;
    fixture::cleanup_ship(&db, Some(&c.world), f).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
