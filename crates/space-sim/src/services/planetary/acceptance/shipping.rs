//! Surface to cargo and journal expiry. The ship is positioned for pickup
//! separately from the warp request: this test does not drive destiny ticks.
use super::*;
use crate::services::{inventory as holds, inventory::persistent_debris as expiry, ship};
use infinity_core::time::filetime_now;
use infinity_storage::dao::{items::loot_rights, jobs};

async fn pickup(c: &mut Client, row: launch::Launch, product: i32) {
    let item = row.item_id;
    let system = row.solar_system_id;
    let ship = Identity::from_session(&c.session).ship_id.unwrap();
    let cargo = load_items(&c.db, ItemQuery::Location(item)).await.unwrap();
    assert_eq!(cargo.len(), 1);
    assert_eq!((cargo[0].type_id, cargo[0].quantity), (product, 2));
    let root = loot_rights::root(&c.db, item).await.unwrap().unwrap();
    assert_eq!(root.type_id, 2263);
    assert_eq!(root.pos, [row.x, row.y, row.z]);
    assert_eq!(planetary_launch::resolve(&c.db, row.owner_id, system, row.launch_id).await.unwrap(), item);
    assert!(c.world.with(system, move |s| s.contains(item)).await.unwrap());
    let args = [Value::unicode("launch"), Int(row.launch_id)];
    let mut warp = Call { request: None, service: "beyonce", method: "CmdWarpToStuff", args: &args,
        kwargs: &Value::None, bound: true, bind_params: None };
    let result = Box::pin(ship::dispatch(c, &warp)).await.unwrap();
    harness::capture_call(&warp, &result);
    result.unwrap();
    warp.method = "CmdStop";
    warp.args = &[];
    Box::pin(ship::dispatch(c, &warp)).await.unwrap().unwrap();
    c.world.with(system, move |s| {
        assert_eq!(s.ball(item).unwrap().type_id, 2263);
        s.set_ball_position(ship, [row.x + 100., row.y, row.z], |_, _| true);
    }).await.unwrap();
    assert!(c.world.after(system, 2_000).await);
    assert!(c.world.with(system, move |s| s.visible_to(row.owner_id, item)).await.unwrap());
    let stack = cargo[0].item_id;
    let args = [Value::list([Int(stack)]), Int(item)];
    let binding = Value::tuple([Int(ship)]);
    let kwargs = Value::dict([("flag", int(FLAG_CARGO))]);
    let take = Call { request: None, service: holds::INVENTORY, method: "MultiAdd", args: &args,
        kwargs: &kwargs, bound: true, bind_params: Some(&binding) };
    let result = Box::pin(holds::dispatch(c, &take)).await.unwrap();
    harness::capture_call(&take, &result);
    result.unwrap();
    let taken = load_items(&c.db, ItemQuery::IdAt(stack, ship)).await.unwrap();
    assert_eq!(taken[0].quantity, 2);
    assert!(launch::by_id(&c.db, row.launch_id).await.unwrap().is_none());
    assert!(loot_rights::root(&c.db, item).await.unwrap().is_none());
    assert!(c.world.with(system, move |s| s.ball(item).is_none()).await.unwrap());
}

async fn expired_history(c: &mut Client, site: &Site, owner: i64) {
    // Create a second shipment at its historical timestamp, not by rewriting
    // the live launch's independent scheduler and inventory deadlines.
    let now = filetime_now();
    let planet = site.planet.id;
    let product = site.product;
    let sde = c.sde.clone();
    let result: ResultOf<launch::Launch> = c.db.transaction(move |tx, out: &mut Outbox| {
        let sde = sde.clone();
        Box::pin(async move {
            let row = planetary_launch::create(tx, out, &sde, owner, planet,
                now - 5 * FILETIME_DAY, &Goods::from([(product, 1)])).await?;
            launch::insert(tx, &row).await?;
            Ok(row)
        })
    }, |row, _| async move { Ok(row) }).await;
    let row = result.unwrap();
    assert_eq!(row.expires_at, now);
    assert!(planetary_launch::resolve(&c.db, owner, site.planet.system, row.launch_id).await.is_err());
    let job = expiry::job(row.item_id, row.expires_at);
    assert_eq!(jobs::cancel(&c.db, &job.id).await.unwrap(), 1);
    expiry::handle(c.db.clone(), c.world.clone(), job).await.unwrap();
    assert!(loot_rights::root(&c.db, row.item_id).await.unwrap().is_none());
    assert!(launch::by_id(&c.db, row.launch_id).await.unwrap().is_some());
    site.rpc(c, "DeleteLaunch", &[Int(row.launch_id)]).await.unwrap();
    assert!(launch::history(&c.db, owner).await.unwrap().is_empty());
}

pub(super) async fn run(c: &mut Client, site: &Site, cc: i64, port: i64, program: i64) {
    let owner = Identity::from_session(&c.session).char_id;
    let goods = |q| Value::Dict(vec![(int(site.product), Int(q))]);
    let path = Value::list([Int(port), Int(cc)]);
    let before = site.graph(c).await;
    let transfer = [path, goods(3)];
    let reply = site.rpc(c, "UserTransferCommodities", &transfer).await.unwrap();
    let times = wire::seq(&reply).unwrap();
    assert_eq!(times, &[Int(before.time), Int(before.time + 5 * FILETIME_MINUTE)]);
    assert!(matches!(site.rpc(c, "UserTransferCommodities", &transfer).await,
        Err(CallError::User { msg, .. }) if msg == MSG_ROUTE_FAILED_VALIDATION_EXPEDITED_SOURCE_NOT_READY));
    let balance = cash::balance(&c.db, owner).await.unwrap();
    let method = "UserLaunchCommodities";
    assert!(matches!(site.rpc(c, method, &[Int(cc), goods(4)]).await,
        Err(CallError::User { msg, .. }) if msg == MSG_CANNOT_LAUNCH_COMMODITIES_NOT_FOUND));
    assert_eq!(cash::balance(&c.db, owner).await.unwrap(), balance);
    site.rpc(c, method, &[Int(cc), goods(2)]).await.unwrap();
    assert!(matches!(site.rpc(c, method, &[Int(cc), goods(1)]).await,
        Err(CallError::User { msg, .. }) if msg == MSG_CANNOT_LAUNCH_COMMAND_PIN_NOT_READY));
    let charged = cash::balance(&c.db, owner).await.unwrap();
    let tax = c.sde.planetary.commodities[&site.product].export_tax;
    assert_eq!(charged.checked_add(IskAmount::from_isk(2. * 0.15 * tax).unwrap()).unwrap(), balance);
    let graph = site.graph(c).await;
    assert_eq!(graph.pins[&cc].contents[&site.product], 1);
    assert_eq!(graph.pins[&port].contents[&site.product] + 3, before.pins[&port].contents[&site.product]);
    let launches = launch::history(&c.db, owner).await.unwrap();
    assert_eq!(launches.len(), 1);
    let row = launches[0];
    assert_eq!(row.expires_at - row.launch_time, 5 * FILETIME_DAY);
    assert!(matches!(site.rpc(c, "DeleteLaunch", &[Int(row.launch_id)]).await, Err(CallError::User { .. })));
    site.rpc(c, "UserAbandonPlanet", &[]).await.unwrap();
    assert!(network::load(&c.db, owner, site.planet.id).await.unwrap().is_none());
    assert_eq!(cash::balance(&c.db, owner).await.unwrap(), charged);
    let segments = network::segments(&c.db, site.planet.id, site.raw).await.unwrap().into_iter()
        .filter(|s| s.program_id == program).collect::<Vec<_>>();
    assert_eq!(segments.len(), 2);
    assert!(segments.iter().all(|v| v.end_time == graph.time && v.end_time > v.install_time));
    let pressure: Vec<_> = segments.iter().map(|v| resources::Pressure {
        program_id: v.program_id, head_id: v.head_id,
        latitude: v.point.latitude, longitude: v.point.longitude,
        head_radius: v.head_radius, install_time: v.install_time, end_time: v.end_time,
    }).collect();
    let sample = |rows: &[resources::Pressure]| {
        resources::generate(site.planet.id, site.raw, graph.time, rows).unwrap()
            .sample(pressure[0].latitude, pressure[0].longitude)
    };
    let single = sample(&pressure[..1]);
    assert!(sample(&pressure) < single && single < sample(&[]));
    site.rpc(c, "GetMyLaunchesDetails", &[]).await.unwrap();
    Box::pin(pickup(c, row, site.product)).await;
    expired_history(c, site, owner).await;
}

pub(super) async fn cleanup(db: &Db, owner: i64, planet: i64, mut program: Option<i64>) {
    if let Some(n) = network::load(db, owner, planet).await.unwrap() {
        program = program.or_else(|| n.pins.values().find_map(|p| p.program.map(|g| g.program_id)));
        assert!(save::abandon(db, &n).await.unwrap());
    }
    if let Some(id) = program {
        infinity_storage::dao::planetary::cleanup_program(db, planet, id).await.unwrap();
    }
    for row in launch::history(db, owner).await.unwrap() {
        jobs::cancel(db, &expiry::job_id(row.item_id)).await.unwrap();
        assert!(launch::forget(db, owner, row.launch_id, row.expires_at).await.unwrap());
    }
}
