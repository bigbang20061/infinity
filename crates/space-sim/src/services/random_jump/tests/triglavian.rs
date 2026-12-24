//! Pochven and new-player travel using real per-type spool deadlines.
//! Resident coverage checks include every published type and every former-neighbour
//! extraction anchor; only the shortest actual entry/exit and Exordium are deployed.
use super::*;
use infinity_sde::random_jump::{self as pools, BORDER, HOME, INTERNAL, KRAI_PERUN, KRAI_SVAROG, KRAI_VELES, MINOR_VICTORY, EXTRACTION, EXORDIUM};

fn coverage(sde: &infinity_sde::Sde) {
    let now = infinity_core::time::filetime_now();
    let mut counts = [0, 0];
    let mut expired = Vec::new();
    for ty in sde.types.iter().filter(|ty| ty.published == Some(true) && ty.group_id.is_some_and(|group| KEY_GROUPS.contains(&group))) {
        let attrs = attributes::Attributes::read(ty).unwrap();
        let family = KEY_GROUPS.iter().position(|group| Some(*group) == ty.group_id).unwrap();
        counts[family] += 1;
        assert_eq!(Some(attrs.radius_m), ty.attribute(infinity_core::consts::random_jump::ATTR_RADIUS));
        assert_eq!(attrs.max_ships as f64, ty.attribute(infinity_core::consts::random_jump::ATTR_MAX_SHIPS).unwrap());
        assert_eq!(attrs.spool_seconds.map(|seconds| seconds as f64), ty.attribute(infinity_core::consts::random_jump::ATTR_SPOOL_SECONDS));
        assert_eq!(attrs.pvp_seconds.map(|seconds| seconds as f64), ty.attribute(infinity_core::consts::random_jump::ATTR_PVP_SECONDS));
        if attrs.expired(now) { expired.push(ty.type_id); continue; }
        assert!(attrs.spool_seconds.is_some_and(|seconds| seconds > 0));
        let source = fixture::source(sde, ty.type_id);
        let candidates = destination::candidates(sde, source, 0, &attrs).unwrap();
        assert!(!candidates.is_empty());
        if let Some(list) = attrs.location_list {
            let expected = if list == EXTRACTION { sde.random_jump.extraction(source).unwrap() } else { sde.random_jump.pool(list).unwrap() };
            assert_eq!(candidates, expected.iter().copied().filter(|id| *id != source).collect::<Vec<_>>());
        } else {
            // Independently BFS the resident normal-space graph: disconnected
            // systems are not legal just because a distance lookup is missing.
            let mut distances = std::collections::HashMap::from([(source, 0_i64)]);
            let mut queue = std::collections::VecDeque::from([source]);
            while let Some(id) = queue.pop_front() {
                let distance = distances[&id] + 1;
                for gate in sde.map.celestials(id).filter_map(|row| sde.map.stargate(row.item_id)) {
                    let Some(next) = gate.dest_solar_system_id else { continue };
                    if pools::is_normal_kspace(&sde.map, next) && !distances.contains_key(&next) {
                        distances.insert(next, distance); queue.push_back(next);
                    }
                }
            }
            for id in candidates {
                let system = sde.map.system(id).unwrap();
                assert!(pools::is_normal_kspace(&sde.map, id));
                assert!(system.security.unwrap() <= 0.0);
                assert_ne!(system.region_id, sde.map.system(source).unwrap().region_id);
                assert!(distances.get(&id).is_some_and(|hops| *hops >= attrs.minimal_jumps.unwrap()));
            }
        }
    }
    assert_eq!(counts, [14, 17]);
    expired.sort_unstable();
    assert_eq!(expired, [60721, 60723, 83925, 83928, 83929]);
    for (list, count) in [(KRAI_PERUN, 9), (KRAI_SVAROG, 9), (KRAI_VELES, 9), (BORDER, 6), (INTERNAL, 18), (HOME, 3), (MINOR_VICTORY, 28), (EXORDIUM, 53)] {
        assert_eq!(sde.random_jump.pool(list).unwrap().len(), count);
    }
    let definition: serde_json::Value = serde_json::from_str(include_str!("../pools.json")).unwrap();
    let origins = definition["extraction"]["origins"].as_array().unwrap();
    assert_eq!(origins.len(), 27);
    let radius = definition["extraction"]["radius_ly"].as_f64().unwrap() * infinity_core::consts::random_jump::METERS_PER_LIGHT_YEAR;
    for row in origins {
        let origin = row["origin"].as_i64().unwrap();
        assert!(pools::is_pochven(&sde.map, origin));
        let anchors = row["anchors"].as_array().unwrap();
        assert!(!anchors.is_empty());
        let mut center = [0.0; 3];
        for anchor in anchors {
            let id = anchor.as_i64().unwrap();
            assert!(pools::is_normal_kspace(&sde.map, id));
            let system = sde.map.system(id).unwrap();
            for (sum, coordinate) in center.iter_mut().zip([system.x.unwrap(), system.y.unwrap(), system.z.unwrap()]) { *sum += coordinate / anchors.len() as f64; }
        }
        let expected: std::collections::BTreeSet<_> = sde.map.systems().filter(|system| pools::is_normal_kspace(&sde.map, system.solar_system_id)
            && crate::space::dist(center, [system.x.unwrap(), system.y.unwrap(), system.z.unwrap()]) <= radius)
            .map(|system| system.solar_system_id).collect();
        assert!(!expected.is_empty());
        assert_eq!(sde.random_jump.extraction(origin).unwrap().iter().copied().collect::<std::collections::BTreeSet<_>>(), expected);
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run serially"]
async fn pochven_entry_exit_and_exordium_solo_obey_resident_pools_and_real_spools() {
    let (db, sde) = fixture::resident().await;
    coverage(&sde);
    let shortest = |exit: bool| sde.types.iter().filter(|ty| ty.published == Some(true) && ty.group_id == Some(KEY_GROUPS[1]))
        .filter_map(|ty| {
            let attrs = attributes::Attributes::read(ty).unwrap();
            (!attrs.expired(infinity_core::time::filetime_now()) && matches!(attrs.location_list, Some(MINOR_VICTORY | EXTRACTION)) == exit)
                .then(|| (attrs.spool_seconds.unwrap(), ty.type_id))
        }).min().unwrap();
    let entry = shortest(false);
    let exit = shortest(true);
    // SDE Exordium dedicated solo filament; no timer override is installed.
    let solo = 95274;
    let solo_attrs = attributes::Attributes::read(sde.types.get(solo).unwrap()).unwrap();
    assert_eq!(solo_attrs.spool_seconds, Some(3));
    assert_eq!(solo_attrs.pvp_seconds, None);
    assert!(entry.0 + exit.0 + solo_attrs.spool_seconds.unwrap() < 480);
    for ty in [entry.1, exit.1, solo] {
        let source = fixture::source(&sde, ty);
        let mut f = fixture::new(db.clone(), sde.clone(), source, &[ty], 1, ty != solo).await;
        let result = crate::tests::catch_scenario(async {
            let attrs = attributes::Attributes::read(sde.types.get(ty).unwrap()).unwrap();
            if ty == solo {
                assert!(sde.map.system(source).unwrap().security.unwrap() >= 0.45);
                assert!(f.world.online_session(f.ships[0].character).unwrap().fleet_id.is_none());
                assert!(infinity_storage::dao::skills::training::total(&db, f.ships[0].character).await.unwrap() <= attrs.sp_limit.unwrap());
            }
            let candidates = destination::candidates(&sde, source, f.ships[0].character, &attrs).unwrap();
            assert_eq!(f.deploy(0).await.success(), Value::None);
            let trace = f.trace().await;
            assert_eq!(trace.type_id, if ty == solo { 53451 } else { 56693 }, "family-specific trace type");
            f.wait_ready(&trace, ty).await;
            assert_eq!(f.click(0, trace.id).await.success().items().unwrap()[1], Value::None);
            let dest = f.world.online_session(f.ships[0].character).unwrap().system_id.unwrap();
            assert!(candidates.contains(&dest));
            assert_eq!(f.quantity(0).await, 1);
            assert!(f.world.ball(source, trace.id).await.is_none());
            assert!(f.world.ball(source, f.ships[0].ship).await.is_none());
            let ball = f.world.ball(dest, f.ships[0].ship).await.unwrap();
            assert_ne!(ball.cloak, 0);
            assert!(ball.cloak_until > infinity_core::time::filetime_now());
            let pvp = infinity_storage::dao::characters::crimewatch::durable_state(&db, f.ships[0].character).await.unwrap().unwrap().pvp_until;
            if ty == solo {
                assert!(pools::is_exordium(&sde.map, dest));
                assert_eq!(pvp, 0, "Exordium creates no persistent PvP deadline");
                assert!(crate::services::crimewatch::control::snapshot(&db, f.ships[0].character).await.unwrap().pvp.is_none());
            } else {
                assert!(pvp > infinity_core::time::filetime_now());
                assert_eq!(pools::is_pochven(&sde.map, dest), ty == entry.1);
            }
        }).await;
        f.finish().await;
        if let Err(error) = result { std::panic::resume_unwind(error); }
    }
}
