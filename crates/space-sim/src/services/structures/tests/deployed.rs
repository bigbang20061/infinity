//! structureDeployment.Anchor through structureProfiles and bound beyonce transfer.
//! Keep the same clients across mutations: docking decisions must not need a relog.
use super::{Bool, Client, Db, Float, Int, List, ROLE_DIRECTOR, ROLE_STATION_MANAGER, Value,
    client, fixture, row, rpc, value_field};
use crate::services::{crimewatch::law::LawCold, ship::balls};
use infinity_core::{consts::FLAG_CARGO, session::OnlineSession};
use infinity_service::call::CallError;
use infinity_storage::dao::{items::{creation, ship_assembly, space_ships::FreeShip}, structures::state};

async fn deploy(c: &mut Client, actor: i64, corp: i64) -> [i64; 2] {
    let map = c.sde.map.systems().find(|m| {
        let id = m.solar_system_id;
        (30_000_001..31_000_000).contains(&id) && m.name.is_some() && m.constellation_id.is_some()
            && m.region_id.is_some() && m.region_id != Some(10000070) && m.faction_id != Some(500026)
            && !c.sde.structures.anchor_blocked(id as i32) && c.sde.map.celestials(id).next().is_some()
            && !infinity_service::security::highsec_system(&c.sde, id)
    }).unwrap();
    let system = map.solar_system_id;
    let prefix = map.name.clone().unwrap();
    let pos = [fixture::space_arena_x(&c.sde, system) + 20_000_000.0, 0.0, 0.0];
    c.world.system(system).await.unwrap();
    let ship = creation::positioned(&c.db, 20185, actor, system, pos).await.unwrap();
    ship_assembly::begin_new(&c.db, &[ship]).await.unwrap();
    c.db.execute("UPDATE game.characters SET ship_id=$2,station_id=NULL,solar_system_id=$3,
        constellation_id=$4,region_id=$5 WHERE character_id=$1",
        &[&actor, &ship, &system, &map.constellation_id, &map.region_id]).await.unwrap();
    c.session.apply(vec![("shipid", Int(ship)), ("solarsystemid", Int(system)), ("solarsystemid2", Int(system))]);
    let hull = FreeShip { item_id: ship, type_id: 20185, owner_id: actor, corporation_id: corp, alliance_id: 0, pos };
    let mut roots = [0_i64; 2];
    for id in &mut roots {
        *id = c.db.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton)
            VALUES (35832,$1,$2,$3,1,false) RETURNING item_id", &[&actor, &ship, &FLAG_CARGO])
            .await.unwrap().get("item_id");
    }
    {
        let cold = LawCold::acquire(&c.world).await;
        let mut prepared = balls::piloted(&c.db, c.sde.clone(), &hull, actor, 0.0).await.unwrap();
        balls::bind_law(&mut prepared, &c.world, &cold).await.unwrap();
        c.world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
    }
    for (id, dx) in [(roots[0], -750_000.0), (roots[1], 750_000.0)] {
        rpc(c, "Anchor", &[Int(id), Float(dx), Float(0.0), Float(0.0), Value::None,
            Value::unicode(format!("{prefix} - Haven {id}")), Value::unicode(""), Int(255), Int(18),
            Value::Dict(vec![])], None).await.unwrap();
    }
    roots
}

async fn docking(c: &mut Client, id: i64, allowed: bool) {
    assert_eq!(rpc(c, "CharacterHasSetting", &[Int(id), Int(19)], None).await.unwrap(), Bool(allowed));
}

async fn in_use(c: &mut Client, profile: i64, count: i64) {
    let err = rpc(c, "DeleteProfile", &[Int(profile)], None).await.unwrap_err();
    let CallError::User { msg, dict } = err else { panic!("expected profile in use") };
    assert_eq!(msg, "CannotDeleteStructureProfileInUse");
    assert_eq!(dict, [(String::from("numStructures"), Int(count))]);
}

async fn default_profile(c: &mut Client) -> i64 {
    let profiles = rpc(c, "GetProfiles", &[], None).await.unwrap();
    let [profile] = profiles.items().unwrap() else { panic!("expected initial default") };
    value_field(profile, "profileID").unwrap().as_int().unwrap()
}

async fn exercise(c: &mut Client, recipient: &mut Client, manager: i64) {
    let actor = c.session.int("charid").unwrap();
    let corp = c.session.int("corpid").unwrap();
    let new = recipient.session.int("corpid").unwrap();
    let target = default_profile(recipient).await;
    rpc(recipient, "RegisterNewAcceptStructureSettings", &[Bool(true)], Some(new)).await.unwrap();
    let default = default_profile(c).await;
    let [a, b] = Box::pin(deploy(c, actor, corp)).await;
    in_use(c, default, 2).await;
    for id in [a, b] {
        let installed = state::get(&c.db, id).await.unwrap().unwrap();
        assert_eq!((installed.owner_corp_id, installed.profile_id, installed.state), (corp, default, 115));
        docking(c, id, true).await;
    }
    let private = rpc(c, "CreateProfile", &[Value::unicode("Restricted"), Value::unicode("")], None)
        .await.unwrap().as_int().unwrap();
    let mut session = OnlineSession::from_session(&c.session).unwrap();
    session.character_id = manager;
    session.corporation_role = ROLE_STATION_MANAGER;
    session.station_id = Some(a);
    session.system_id = c.session.int("solarsystemid");
    let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
    c.world.register_pilot(manager, tx);
    c.world.set_online_session(manager, Some(session));
    let mut notices = |expected: &[(&str, Vec<Value>)]| {
        let mut pending = expected.to_vec();
        while let Ok((name, args)) = events.try_recv() {
            let index = pending.iter().position(|(n, v)| name == *n && *v == args)
                .unwrap_or_else(|| panic!("unexpected event {name} {args:?}"));
            pending.swap_remove(index);
            #[cfg(feature = "tests-content")]
            crate::services::tests::capture_notice(&name, &args);
        }
        assert!(pending.is_empty(), "missing events {pending:?}");
    };
    let before = state::get(&c.db, a).await.unwrap();
    assert!(matches!(rpc(c, "ChangeProfiles", &[List(vec![Int(a), Int(i64::MAX)]), Int(private)], None).await,
        Err(CallError::User { .. })));
    assert_eq!(state::get(&c.db, a).await.unwrap(), before);
    docking(c, a, true).await;
    notices(&[]);

    assert_eq!(rpc(c, "ChangeProfiles", &[List(vec![Int(b), Int(a), Int(a)]), Int(private)], None).await.unwrap(), Value::None);
    notices(&[("OnCorporationStructuresUpdated", vec![]), ("OnStructureServiceChanged", vec![Int(a)]),
        ("OnDockingAccessChangedForCurrentSolarSystem", vec![])]);
    in_use(c, private, 2).await;
    for id in [a, b] {
        assert_eq!(state::get(&c.db, id).await.unwrap().unwrap().profile_id, private);
        docking(c, id, false).await;
    }
    let group: i64 = c.db.query_one("INSERT INTO game.access_groups(creator_id,name) VALUES ($1,'Docking') RETURNING group_id",
        &[&actor]).await.unwrap().get("group_id");
    c.db.execute("INSERT INTO game.access_group_members(group_id,member_id,membership_type) VALUES ($1,$2,0)",
        &[&group, &corp]).await.unwrap();
    rpc(c, "SaveProfileSettings", &[Int(private), List(vec![row(19, 0.0, group)])], None).await.unwrap();
    notices(&[("OnProfileSettingsChange", vec![List(vec![Int(private)])]),
        ("OnStructureServiceChanged", vec![Int(a)]), ("OnDockingAccessChangedForCurrentSolarSystem", vec![])]);
    docking(c, a, true).await;
    c.db.execute("INSERT INTO game.access_group_members(group_id,member_id,membership_type) VALUES ($1,$2,3)",
        &[&group, &actor]).await.unwrap();
    docking(c, a, false).await;
    c.db.execute("DELETE FROM game.access_group_members WHERE group_id=$1 AND member_id=$2", &[&group, &actor]).await.unwrap();
    docking(c, a, true).await;
    docking(recipient, a, false).await;

    // Skip the real-time anchoring wait only; transfer still goes through the bound park RPC.
    assert_eq!(c.db.execute("UPDATE game.structures SET state=102,timer_start=NULL,timer_end=NULL,
        phase_generation=phase_generation+2,revision=revision+1 WHERE structure_id=$1 AND state=115", &[&a]).await.unwrap(), 1);
    let info = rpc(c, "GetStructureInfo", &[Int(a)], None).await.unwrap();
    assert_eq!(value_field(&info, "ownerID"), Some(&Int(corp)));
    rpc(c, "CmdTransferCorpAssetOwnership", &[Int(a), Int(corp), Int(new)], None).await.unwrap();
    notices(&[("OnCorporationStructuresUpdated", vec![]), ("OnDockingAccessChangedForCurrentSolarSystem", vec![])]);
    let moved = state::get(&c.db, a).await.unwrap().unwrap();
    assert_eq!((moved.owner_corp_id, moved.profile_id), (new, target));
    let info = rpc(recipient, "GetStructureInfo", &[Int(a)], None).await.unwrap();
    assert_eq!(value_field(&info, "ownerID"), Some(&Int(new)));
    assert_eq!(value_field(&info, "profileID"), Some(&Int(target)));
    docking(c, a, false).await;
    docking(recipient, a, true).await;
    docking(c, b, true).await;
    in_use(c, private, 1).await;
    let retained = state::get(&c.db, b).await.unwrap();
    assert!(matches!(rpc(c, "ChangeProfiles", &[List(vec![Int(b), Int(a)]), Int(default)], None).await,
        Err(CallError::User { .. })));
    assert_eq!(state::get(&c.db, b).await.unwrap(), retained);
    assert_eq!(state::get(&c.db, a).await.unwrap(), Some(moved));
    notices(&[]);
    c.world.unregister_pilot_generation(manager, None);
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn deployed_profile_bindings_and_live_docking() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let pilot = fixture::create(&db).await.unwrap();
    let observer = fixture::create(&db).await.unwrap();
    let buyer = fixture::create(&db).await.unwrap();
    let (actor, manager, receiver) = (pilot.character, observer.character, buyer.character);
    let corp = fixture::create_corporation(&db, actor, 60003760).await.unwrap();
    let new = fixture::create_corporation(&db, receiver, 60003760).await.unwrap();
    fixture::assign_corporation(&db, actor, corp, ROLE_DIRECTOR).await.unwrap();
    fixture::assign_corporation(&db, manager, corp, ROLE_STATION_MANAGER).await.unwrap();
    fixture::assign_corporation(&db, receiver, new, ROLE_DIRECTOR).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (mut c, _peer) = client(test_db.clone(), actor).await;
        let (mut recipient, _buyer_peer) = client(test_db, receiver).await;
        c.session.apply(vec![("corpid", Int(corp)), ("corprole", Int(ROLE_DIRECTOR))]);
        recipient.session.apply(vec![("corpid", Int(new)), ("corprole", Int(ROLE_DIRECTOR))]);
        fixture::organization_content(&c.db, &c.sde, &c.world).await;
        Box::pin(exercise(&mut c, &mut recipient, manager)).await;
    }).await;
    db.execute("DELETE FROM game.jobs j USING game.structures s WHERE s.deployed_by=$1
        AND j.kind='structure.phase' AND j.payload::jsonb->>'item'=s.structure_id::text", &[&actor]).await.unwrap();
    db.execute("DELETE FROM game.structures WHERE deployed_by=$1", &[&actor]).await.unwrap();
    db.execute("DELETE FROM game.structure_profiles WHERE owner_corp_id IN ($1,$2)", &[&corp,&new]).await.unwrap();
    db.execute("DELETE FROM game.access_groups WHERE creator_id IN ($1,$2,$3,$4)", &[&corp,&new,&actor,&receiver]).await.unwrap();
    db.execute("UPDATE game.characters SET ship_id=NULL WHERE character_id=$1", &[&actor]).await.unwrap();
    fixture::cleanup_corporation(&db, corp, &[actor, manager], 0).await.unwrap();
    fixture::cleanup_corporation(&db, new, &[receiver], 0).await.unwrap();
    for f in [pilot, observer, buyer] { fixture::cleanup(&db, f).await.unwrap(); }
    result.unwrap();
}
