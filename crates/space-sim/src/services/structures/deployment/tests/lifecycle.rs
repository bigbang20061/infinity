//! Committed structureDeployment requests, durable timer delivery and bound ship.Scoop.
//! Only the clock is accelerated: each handler reads its own committed structure row.
use super::*;
use crate::{db::Db, services::{ship::balls, tests::{client, fixture, capture_call}}};
use infinity_core::consts::{FLAG_CARGO, GROUP_SOLAR_SYSTEM};
use infinity_storage::{dao::items::{creation, loading::{load_items, ItemQuery}, space_ships::FreeShip}, jobs::Job};
use Value::{Float, Int};

async fn request(c: &mut Client, method: &str, args: &[Value]) -> CallResult {
    let bind = (method == "Scoop").then(|| Value::tuple([
        Int(c.session.int("solarsystemid").unwrap()), Int(i64::from(GROUP_SOLAR_SYSTEM)),
    ]));
    let service = match method {
        "Scoop" => "ship",
        "Anchor" | "Unanchor" | "CancelUnanchor" | "RenameStructure" => "structureDeployment",
        _ => "structureDirectory",
    };
    let call = Call {
        request: None, service,
        method, args, kwargs: &Value::None, bound: bind.is_some(), bind_params: bind.as_ref(),
    };
    let result = Box::pin(crate::services::dispatch(c, &call)).await;
    capture_call(&call, &result);
    result
}

async fn directory(c: &mut Client, row: &Structure) {
    let id = Int(row.structure_id);
    let sys = Int(row.solar_system_id);
    let info = request(c, "GetStructureInfo", std::slice::from_ref(&id)).await.unwrap();
    assert_eq!(infinity_service::values::value_field(&info, "itemID"), Some(&id));
    let renamed = Value::unicode(row.name.replace(" - Haven", " - Harbor"));
    request(c, "RenameStructure", &[id.clone(), renamed.clone()]).await.unwrap();
    let updated = request(c, "GetStructureInfo", std::slice::from_ref(&id)).await.unwrap();
    assert_eq!(infinity_service::values::value_field(&updated, "itemName"), Some(&renamed));
    assert_eq!(request(c, "GetStructureDescription", std::slice::from_ref(&id)).await.unwrap(), Value::unicode("Home"));
    request(c, "SetStructureDescription", &[id.clone(), Value::unicode("Harbor")]).await.unwrap();
    assert_eq!(request(c, "GetStructureDescription", std::slice::from_ref(&id)).await.unwrap(), Value::unicode("Harbor"));
    let listing = request(c, "GetMyCorporationStructures", &[]).await.unwrap();
    assert!(matches!(listing, Value::Dict(rows) if rows.iter().any(|(key, _)| key == &id)));
    let map = request(c, "GetStructureMapData", std::slice::from_ref(&sys)).await.unwrap();
    assert!(map.items().unwrap().iter().any(|item| infinity_service::values::value_field(item, "itemID") == Some(&id)));
    assert_eq!(request(c, "GetMyCharacterStructures", &[]).await.unwrap(), Value::Dict(vec![]));
    assert_eq!(request(c, "GetMyDockableStructures", &[sys]).await.unwrap(), Value::list([]));
    assert_eq!(request(c, "CheckMyDockingAccessToStructures", &[Value::list([id])]).await.unwrap(), Value::list([]));
    let owner = c.session.int("allianceid").unwrap_or(row.owner_corp_id);
    assert_eq!(request(c, "GetValidWarHQs", &[Int(owner)]).await.unwrap(), Value::list([]));
    for method in ["GetMyAccessibleOnlineCynoBeaconStructures", "GetSolarSystemsWithBeacons",
        "GetNearbyJumpBridges"] {
        assert_eq!(request(c, method, &[]).await.unwrap(), Value::list([]));
    }
    assert_eq!(request(c, "GetJumpBridgesWithMyAccess", &[]).await.unwrap(), Value::tuple([(); 3].map(|_| Value::list([]))));
}

// Preserve the actor's original inner DoDestinyUpdate bytes, not reconstructed Ball values.
async fn capture_scene(c: &Client, system: i64, rx: &mut tokio::sync::mpsc::UnboundedReceiver<crate::space::SceneDelivery>) {
    let (ack, flushed) = tokio::sync::oneshot::channel();
    c.world.with(system, move |s| s.queue_destiny_flush(ack)).await.unwrap();
    flushed.await.unwrap();
    while let Ok(delivery) = rx.try_recv() {
        if let crate::space::SceneDelivery::Destiny(batch) = delivery {
            for value in batch.payloads(false) {
                let Value::SharedBytes(bytes) = value else { panic!("missing Destiny payload") };
                let record = serde_json::json!({"kind": "destiny", "payload_hex": infinity_core::hash::hex_bytes(&bytes)});
                println!("FW_NATIVE_CAPTURE {record}");
            }
        }
    }
}

async fn scheduled(db: &Db, deadline: Deadline) -> Job {
    let id = deadline.id();
    let row = db.query_one("SELECT kind,due_at,payload FROM game.jobs WHERE job_id=$1 AND state='scheduled'",
        &[&id]).await.unwrap();
    let job = Job { id, kind: row.get("kind"), due_at: row.get("due_at"), payload: row.get("payload") };
    assert!(serde_json::from_str::<Deadline>(&job.payload).unwrap() == deadline);
    job
}

// Shift both persisted copies together. Keep the original lifetime, generation and job ID.
async fn expire(db: &Db, id: i64, deadline: Deadline) -> Job {
    let job = scheduled(db, deadline).await;
    let due = filetime_now() - FILETIME_SECOND;
    assert_eq!(db.execute("WITH changed AS (
        UPDATE game.structures SET
            timer_start=CASE WHEN timer_end=$2 THEN timer_start+($3::bigint-$2) ELSE timer_start END,
            timer_end=CASE WHEN timer_end=$2 THEN $3 ELSE timer_end END,
            unanchor_at=CASE WHEN unanchor_at=$2 THEN $3 ELSE unanchor_at END
        WHERE structure_id=$1 AND (timer_end=$2 OR unanchor_at=$2) RETURNING structure_id)
        UPDATE game.jobs SET due_at=$3,payload=jsonb_set(payload::jsonb,'{due}',to_jsonb($3::bigint))::text
        WHERE job_id=$4 AND due_at=$2 AND EXISTS (SELECT FROM changed)",
        &[&id, &job.due_at, &due, &job.id]).await.unwrap(), 1);
    let row = store::get(db, id).await.unwrap().unwrap();
    scheduled(db, Deadline::phase(&row).or_else(|| Deadline::unanchor(&row)).unwrap()).await
}

async fn deliver(c: &Client, job: Job) {
    let registration = jobs::registrations().into_iter().find(|r| r.kind == job.kind).unwrap();
    (registration.handler)(c.db.clone(), c.world.clone(), job).await.unwrap();
}

async fn cancel_and_restart(c: &mut Client, id: i64) -> Job {
    let args = [Int(id)];
    let before = filetime_now();
    request(c, "Unanchor", &args).await.unwrap();
    let first = store::get(&c.db, id).await.unwrap().unwrap();
    let start = first.unanchor_at.unwrap() - 7 * FILETIME_DAY;
    assert!((before..=filetime_now()).contains(&start));
    let old = scheduled(&c.db, Deadline::unanchor(&first).unwrap()).await;
    request(c, "CancelUnanchor", &args).await.unwrap();
    let cancelled = store::get(&c.db, id).await.unwrap().unwrap();
    assert_eq!(cancelled.unanchor_at, None);
    assert_eq!(cancelled.unanchor_generation, first.unanchor_generation + 1);
    assert_eq!(cancelled.phase_generation, first.phase_generation);
    assert!(c.db.query_opt("SELECT 1 FROM game.jobs WHERE job_id=$1", &[&old.id]).await.unwrap().is_none());
    deliver(c, old.clone()).await;
    assert_eq!(store::get(&c.db, id).await.unwrap(), Some(cancelled.clone()));

    request(c, "Unanchor", &args).await.unwrap();
    let restarted = store::get(&c.db, id).await.unwrap().unwrap();
    assert_eq!(restarted.unanchor_generation, cancelled.unanchor_generation + 1);
    let current = expire(&c.db, id, Deadline::unanchor(&restarted).unwrap()).await;
    assert_ne!(old.id, current.id);
    let due = store::get(&c.db, id).await.unwrap().unwrap();
    // Even at the replacement's exact deadline, the cancelled generation cannot package it.
    let mut replay = serde_json::from_str::<serde_json::Value>(&old.payload).unwrap();
    replay["due"] = current.due_at.into();
    deliver(c, Job { due_at: current.due_at, payload: replay.to_string(), ..old }).await;
    assert!(matches!(request(c, "CancelUnanchor", &args).await, Err(CallError::User { .. })));
    assert_eq!(store::get(&c.db, id).await.unwrap(), Some(due));
    current
}

async fn custody(db: &Db, root: i64, owner: i64, location: i64, flag: i32, singleton: bool) {
    let items = load_items(db, ItemQuery::Id(root)).await.unwrap();
    let [item] = items.as_slice() else { panic!("missing or duplicated structure root") };
    assert_eq!((item.item_id, item.type_id, item.quantity), (root, 35832, 1));
    assert_eq!((item.owner_id, item.location_id, item.flag_id, item.singleton), (owner, location, flag, singleton));
}

async fn lifecycle(c: &mut Client, mut hull: FreeShip, system: i64, root: i64) {
    let actor = hull.owner_id;
    let corp = hull.corporation_id;
    let ship = hull.item_id;
    let args = [Int(root)];
    let prefix = c.sde.map.system(system).unwrap().name.as_deref().unwrap();
    let name = format!("{prefix} - Haven");
    let anchor = [Int(root), Float(200_000.0), Float(-100_000.0), Float(0.5), Value::None,
        Value::unicode(name.clone()), Value::unicode("Home"), Int(255), Int(18), Value::Dict(vec![])];
    custody(&c.db, root, actor, ship, FLAG_CARGO, false).await;
    let capture = std::env::var("INFINITY_FW_NATIVE_CAPTURE").as_deref() == Ok("1");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    if capture {
        c.world.observe(system, actor, ship, tx).await.unwrap();
        while rx.try_recv().is_ok() {} // Exclude the pre-deployment SetState.
    }
    request(c, "Anchor", &anchor).await.unwrap();
    if capture { capture_scene(c, system, &mut rx).await; }
    custody(&c.db, root, corp, system, 0, true).await;
    let initial = store::get(&c.db, root).await.unwrap().unwrap();
    assert_eq!((initial.state, initial.deployed_by, initial.owner_corp_id), (115, actor, corp));
    assert_eq!(initial.name, name);
    let point = [hull.pos[0] + 200_000.0, hull.pos[1], hull.pos[2] - 100_000.0];
    assert_eq!([initial.x, initial.y, initial.z], point);
    assert_eq!(c.world.ball(system, root).await.unwrap().pos, point);
    assert_eq!(initial.timer_end, Some(initial.created_at + 900 * FILETIME_SECOND));
    Box::pin(directory(c, &initial)).await;
    if capture { capture_scene(c, system, &mut rx).await; }
    assert!(matches!(request(c, "Unanchor", &args).await, Err(CallError::User { .. })));
    let first = expire(&c.db, root, Deadline::phase(&initial).unwrap()).await;
    deliver(c, first.clone()).await;
    if capture { capture_scene(c, system, &mut rx).await; }
    let anchoring = store::get(&c.db, root).await.unwrap().unwrap();
    assert_eq!((anchoring.state, anchoring.timer_end), (2, Some(first.due_at + FILETIME_DAY)));
    deliver(c, first).await;
    assert_eq!(store::get(&c.db, root).await.unwrap(), Some(anchoring.clone()));
    let second = expire(&c.db, root, Deadline::phase(&anchoring).unwrap()).await;
    deliver(c, second).await;
    let waiting = store::get(&c.db, root).await.unwrap().unwrap();
    assert_eq!((waiting.state, waiting.timer_end, waiting.core_item_id), (102, None, None));
    let job = cancel_and_restart(c, root).await;
    if capture { capture_scene(c, system, &mut rx).await; }
    custody(&c.db, root, corp, system, 0, true).await;
    deliver(c, job.clone()).await;
    assert!(store::get(&c.db, root).await.unwrap().is_none());
    if capture {
        capture_scene(c, system, &mut rx).await;
        c.world.unobserve(actor);
    }
    assert_eq!(request(c, "GetStructureInfo", &args).await.unwrap(), Value::None);
    assert!(matches!(request(c, "Scoop", &args).await, Err(CallError::User { .. })));
    custody(&c.db, root, corp, system, 0, false).await;
    let packages = store::packages_by_system(&c.db, system).await.unwrap();
    let package = packages.iter().find(|item| item.item_id == root).unwrap();
    assert_eq!([package.x, package.y, package.z], point);
    assert_eq!(c.world.ball(system, root).await.unwrap().pos, point);
    let cold = World::new(c.db.clone(), c.sde.clone(), 0);
    cold.system(system).await.unwrap();
    assert_eq!(cold.ball(system, root).await.unwrap().pos, point);
    cold.remove_ball(system, root).await;

    hull.pos = point;
    install(c, system, &hull).await;
    request(c, "Scoop", &args).await.unwrap();
    assert!(matches!(request(c, "Scoop", &args).await, Err(CallError::User { .. })));
    deliver(c, job).await;
    assert!(c.world.ball(system, root).await.is_none());
    assert!(!store::packages_by_system(&c.db, system).await.unwrap().iter().any(|p| p.item_id == root));
    custody(&c.db, root, actor, ship, FLAG_CARGO, false).await;
    let total: i64 = c.db.query_one("SELECT sum(quantity)::bigint AS units FROM game.items
        WHERE type_id=35832 AND owner_id IN ($1,$2)", &[&actor, &corp]).await.unwrap().get("units");
    assert_eq!(total, 1);
}

async fn install(c: &Client, system: i64, hull: &FreeShip) {
    let ship = hull.item_id;
    let prepared = balls::piloted(&c.db, c.sde.clone(), hull, hull.owner_id, 0.0).await.unwrap();
    c.world.with(system, move |scene| {
        scene.take(ship);
        prepared.install(scene, |s, ball| s.add_ship(ball));
    }).await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn deployed_root_survives_cancel_stale_delivery_and_expiry_until_scooped_once() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let pilot = fixture::create(&db).await.unwrap();
    let actor = pilot.character;
    let (mut c, _peer) = client(db.clone(), actor).await;
    let system = c.sde.map.systems().find(|s| s.name.is_some() && s.faction_id != Some(500026)
        && s.region_id != Some(10000070) && !c.sde.structures.anchor_blocked(s.solar_system_id as i32)
        && !infinity_service::security::highsec_system(&c.sde, s.solar_system_id)).unwrap().solar_system_id;
    let corp = fixture::create_corporation(&db, actor, 60003760).await.unwrap();
    let mut deployed = None;
    let result = crate::tests::catch_scenario(Box::pin(async {
        fixture::assign_corporation(&db, actor, corp, ROLE_DIRECTOR).await.unwrap();
        let pos = [1.0e16, 0.0, 0.0];
        let ship = creation::positioned(&db, 20185, actor, system, pos).await.unwrap();
        db.execute("UPDATE game.characters SET station_id=NULL,solar_system_id=$2,ship_id=$3 WHERE character_id=$1",
            &[&actor, &system, &ship]).await.unwrap();
        let root: i64 = db.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton)
            VALUES (35832,$1,$2,$3,1,false) RETURNING item_id", &[&actor, &ship, &FLAG_CARGO]).await.unwrap().get("item_id");
        deployed = Some(root);
        c.login.user_id = pilot.account;
        c.session.apply(vec![("corpid", Int(corp)), ("corprole", Int(ROLE_DIRECTOR)), ("shipid", Int(ship)),
            ("stationid", Value::None), ("solarsystemid", Int(system)), ("solarsystemid2", Int(system))]);
        let hull = FreeShip { item_id: ship, owner_id: actor, type_id: 20185, corporation_id: corp, alliance_id: -1, pos };
        c.world.system(system).await.unwrap();
        install(&c, system, &hull).await;
        c.world.register_pilot(actor, c.notify_tx.clone());
        Box::pin(lifecycle(&mut c, hull, system, root)).await;
    })).await;
    if let Some(id) = deployed {
        db.execute("DELETE FROM game.jobs WHERE kind IN ('structure.phase','structure.unanchor')
            AND split_part(job_id,':',2)=$1", &[&id.to_string()]).await.unwrap();
        db.execute("DELETE FROM game.structures WHERE structure_id=$1", &[&id]).await.unwrap();
        c.world.remove_ball(system, id).await;
    }
    if let Some(ship) = c.session.int("shipid") { c.world.remove_ball(system, ship).await; }
    c.world.unregister_pilot_generation(actor, None);
    db.execute("DELETE FROM game.structure_profiles WHERE owner_corp_id=$1", &[&corp]).await.unwrap();
    db.execute("DELETE FROM game.access_groups WHERE creator_id IN ($1,$2)", &[&corp, &actor]).await.unwrap();
    fixture::cleanup_corporation(&db, corp, &[actor], 0).await.unwrap();
    fixture::cleanup(&db, pilot).await.unwrap();
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
