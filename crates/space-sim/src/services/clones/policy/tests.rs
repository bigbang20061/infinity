use super::*;
use infinity_core::consts::FILETIME_HOUR;

#[test]
fn python_two_cooldown_rounding_and_ready_boundaries() {
    for (hours, rounded) in [(2.5, 3), (3.5, 4)] {
        let ready = 42 + rounded * FILETIME_HOUR;
        assert!(!cooldown_ready(ready - 1, Some(42), hours).unwrap());
        assert!(cooldown_ready(ready, Some(42), hours).unwrap());
        assert!(cooldown_ready(ready + 1, Some(42), hours).unwrap());
    }
    assert_eq!((-2.5_f64).round(), -3.0);
    assert!(cooldown_ready(0, Some(0), -0.5).is_err());
    assert!(cooldown_ready(0, None, 3.5).unwrap());
    assert!(!cooldown_ready(i64::MAX, Some(i64::MAX), 1.0).unwrap());
    assert!(cooldown_ready(i64::MAX, Some(i64::MIN), 1.0).unwrap());
    assert!(cooldown_ready(0, Some(0), f64::MAX).is_err());
}

#[test]
fn validation_labels_include_only_the_catalogued_funds_token() {
    assert_eq!(Issue::Docked.label(), Value::str(messages::clones::VALIDATION_DOCKED));
    assert_eq!(Issue::Duplicate.label(), Value::str(messages::clones::VALIDATION_DUPLICATE));
    assert_eq!(Issue::Funds(infinity_core::isk::IskAmount::from_whole_isk(900_000).unwrap(), infinity_core::isk::IskAmount::ZERO).label(), Value::tuple([Value::str(messages::clones::VALIDATION_FUNDS), Value::dict([("cloneCost", Value::Float(900_000.0))])]));
}
#[cfg(feature = "tests-combat")]

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn enemy_combat_loot_and_fulcrum_access() {
    use crate::services::{self, drones::tests::{fixture::Fixture, resources::delegation}, tests::fixture};
    use infinity_core::consts::*;
    use infinity_service::call::Call;
    let mut f = Fixture::real_system().await;
    let primary = (f.owner, f.ship);
    let mut lost_ship = None;
    let mut enemy_owner = None;
    let result = crate::tests::catch_scenario(async {
        let config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
        fixture::start_content_host(&config, &f.db, &f.sde, &f.world).await;
        f.client.session.apply(vec![("userid", Value::Int(f.account))]);
        let (capture_tx, mut capture_notices) = tokio::sync::mpsc::unbounded_channel();
        f.client.notify_tx = capture_tx.clone();
        f.world.register_pilot(primary.0, capture_tx);
        f.world.set_online_session(primary.0, infinity_core::session::OnlineSession::from_session(&f.client.session));
        let enemy = f.add_pilot().await;
        enemy_owner = Some(enemy.0);
        lost_ship = Some(enemy.1);
        let neutral = f.add_pilot().await;
        let pirate = f.add_pilot().await;
        for (character, faction) in [(primary.0, FACTION_CALDARI), (enemy.0, FACTION_GALLENTE), (pirate.0, FACTION_GURISTAS)] {
            let station = f.sde.map.stations().find(|s| f.sde.facwar.can_enlist_at_station(&f.sde.map, &f.sde.npc_corporations, s.station_id, faction)).unwrap().station_id;
            f.db.execute("UPDATE game.characters SET station_id=$2 WHERE character_id=$1", &[&character, &station]).await.unwrap();
            let now = infinity_core::time::filetime_now();
            f.db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| { let sde = f.sde.clone(); Box::pin(async move {
                infinity_social::facwar::membership::direct_join_in(tx, outbox, &sde, character, faction, now).await.map(|_| ())
            }) }, |v, outbox| std::future::ready(crate::db::outbox::dispatch_world(v, outbox, &f.world))).await.unwrap();
            while let Ok((event, args)) = capture_notices.try_recv() {
                if event == "OnEnlistmentStateUpdated" { services::tests::capture_notice(&event, &args); }
            }
            f.db.execute("UPDATE game.characters SET station_id=NULL WHERE character_id=$1", &[&character]).await.unwrap();
        }
        let hull = f.world.ball(f.system, f.ship).await.unwrap().type_id;
        let (source_ship, enemy_ship) = (primary.1, enemy.1);
        assert_eq!(f.world.with(f.system, move |s| s.current_law_inputs(source_ship).unwrap().war_faction_id).await.unwrap(), Some(FACTION_CALDARI));
        assert_eq!(f.world.with(f.system, move |s| s.current_law_inputs(enemy_ship).unwrap().war_faction_id).await.unwrap(), Some(FACTION_GALLENTE));
        crate::services::crimewatch::control::set_safety(&f.db, &f.world, primary.0, crate::services::crimewatch::control::SafetyLevel::Full).await.unwrap();
        let (web_type, effect, name) = delegation::webifier(&f).unwrap();
        let module = delegation::prepare_webifier(&f, primary.0, primary.1, web_type, &effect).await.unwrap();
        delegation::lock(&mut f, primary.0, enemy.1).await.unwrap();
        let args = [Value::Int(module), Value::str(&name), Value::Int(enemy.1), Value::Int(1)];
        delegation::activate_webifier(&mut f, &args, &Value::None).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let applied = f.world.with(f.system, move |s| s.projections_on(enemy_ship).iter()
                    .any(|p| p.source == services::effects::projection::ProjectionSource::Module(module))).await.unwrap();
                if applied { break; }
                assert!(f.world.after(f.system, 100).await);
            }
        }).await.expect("enemy webifier projection did not commit");
        let web_legal = services::crimewatch::control::snapshot(&f.db, primary.0).await.unwrap();
        assert!(web_legal.criminal.is_none() && web_legal.suspect.is_none());
        // Legal engagement is a separate shared-authority proof, not a webifier timer.
        assert!(!services::crimewatch::classify(&f.db, &f.world, f.system, primary.0, enemy.0).await.unwrap());
        services::crimewatch::apply_engagement(&f.db, &f.world, f.system, primary.0, enemy.0, false).await.unwrap();
        assert!(services::crimewatch::weapons_timer(primary.0).is_some());
        assert!(services::crimewatch::retaliation_allowed(enemy.0, primary.0, infinity_core::time::filetime_now()));
        let legal = services::crimewatch::control::snapshot(&f.db, primary.0).await.unwrap();
        assert!(legal.criminal.is_none());
        assert!(legal.suspect.is_none());
        let stop = Call { request: None, service: "dogmaIM", method: "Deactivate", args: &args[..2], kwargs: &Value::None, bound: false, bind_params: None };
        services::dogma::dispatch(&mut f.client, &stop).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(15), async {
            loop {
                let empty = f.world.with(f.system, move |s| s.projections_on(enemy_ship).is_empty()).await.unwrap();
                if !services::combat::state().active.contains_key(&module) && empty { break; }
                assert!(f.world.after(f.system, 100).await);
            }
        }).await.expect("enemy webifier did not retire and remove its projection");
        delegation::lock(&mut f, primary.0, neutral.1).await.unwrap();
        let neutral_args = [Value::Int(module), Value::str(&name), Value::Int(neutral.1), Value::Int(1)];
        while capture_notices.try_recv().is_ok() {}
        assert!(services::crimewatch::classify(&f.db, &f.world, f.system, primary.0, neutral.0).await.unwrap());
        let Some(CallError::User { msg, dict }) = services::combat::damage::fact_refusal(f.system, crate::space::combat_facts::Refusal::SafetyDenied) else { panic!("expected safety UserError") };
        match delegation::activate_webifier(&mut f, &neutral_args, &Value::None).await {
            Err(CallError::User { msg: actual_msg, dict: actual_dict }) => { assert_eq!(actual_msg, msg); assert_eq!(actual_dict, dict); }
            Err(error) => panic!("unexpected neutral activation error: {error:?}"),
            Ok(_) => {
                let expected = vec![Value::str(&msg), Value::Dict(dict.iter()
                    .map(|(key, value)| (Value::str(key), value.clone())).collect())];
                let neutral_ship = neutral.1;
                let (mut denied, mut observed) = (false, None);
                let refused = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    loop {
                        while let Ok((event, notice)) = capture_notices.try_recv() {
                            if event == "OnRemoteMessage" && notice == expected {
                                services::tests::capture_notice(&event, &notice);
                                denied = true;
                            }
                        }
                        let empty = f.world.with(f.system, move |s| s.projections_on(neutral_ship).is_empty()).await.unwrap();
                        let active = services::combat::state().active.contains_key(&module);
                        observed = Some((denied, active, empty));
                        if denied && !active && empty { break; }
                        assert!(f.world.after(f.system, 100).await);
                    }
                }).await;
                assert!(refused.is_ok(), "neutral safety refusal did not finish: (denied, active, empty)={observed:?}");
            }
        }
        let commodity = f.sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_MATERIAL)
            && ty.volume.is_some_and(|v| v > 0.0 && v < 1.0) && f.sde.is_tradable(ty.type_id)).unwrap().type_id;
        infinity_storage::dao::items::transfers::insert(&f.db, commodity, enemy.0, enemy.1, FLAG_CARGO, 1024).await.unwrap();
        let (source, victim, pilot) = (primary.1, enemy.1, primary.0);
        let effect_id = effect.id;
        let facts = f.world.with(f.system, move |s| s.prepare_combat_source(source, Some(module), Some(effect_id), Some(web_type),
            infinity_service::facts::FactOrigin::Natural, crate::space::targeting::next_generation(), 1, 1,
            move |s| s.pilot_ball(pilot).is_some_and(|ball| ball.id == source))).await.unwrap().unwrap();
        let attempt = services::effects::space_source::PreparedCombatAttempt::new(facts, std::sync::Arc::downgrade(&f.world), f.system)
            .enqueue_canonical(&f.world).await.unwrap();
        let outcome = services::combat::damage::apply_damage_guarded(&f.db, &f.world, f.system, victim, [1e30;4],
            services::combat::damage::DamageSource { attacker_id:Some(pilot), attacker_ball_id:Some(source), source_ship_id:Some(source),
                source_ship_type:Some(hull), weapon_type_id:Some(web_type), facts:Some(attempt.facts()), ..Default::default() }, false, |_| true).await.unwrap().unwrap();
        drop(attempt);
        assert!(outcome.lethal);
        let root = infinity_storage::dao::items::persistent_debris::by_source(&f.db, victim).await.unwrap().unwrap().root;
        assert_eq!(f.world.ball(f.system, root).await.unwrap().war_faction_id(), Some(FACTION_GALLENTE));
        let dropped = infinity_storage::dao::items::loading::load_items(&f.db, infinity_storage::dao::items::loading::ItemQuery::Location(root)).await.unwrap();
        let item = dropped.iter().find(|item| item.type_id == commodity && item.quantity > 0).expect("real material drop").item_id;
        let now = infinity_core::time::filetime_now();
        f.db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| Box::pin(async move { infinity_social::facwar::membership::direct_leave_in(tx, outbox, enemy.0, now).await.map(|_| ()) }), |v, outbox| std::future::ready(crate::db::outbox::dispatch_world(v, outbox, &f.world))).await.unwrap();
        assert_eq!(infinity_storage::dao::items::loot_rights::root(&f.db, root).await.unwrap().unwrap().war_faction_id, Some(FACTION_GALLENTE));
        let cold = crate::space::World::new(f.db.clone(), f.sde.clone(), 1);
        cold.system(f.system).await.unwrap();
        assert_eq!(cold.ball(f.system, root).await.unwrap().war_faction_id(), Some(FACTION_GALLENTE));
        drop(cold);
        f.client.session.apply(vec![("charid", Value::Int(primary.0)), ("shipid", Value::Int(primary.1))]);
        let params = Value::tuple([Value::Int(primary.1)]);
        let take = Call { request: None, service: services::inventory::INVENTORY, method: "Add", args: &[Value::Int(item),Value::Int(root)], kwargs: &Value::None, bound: true, bind_params: Some(&params) };
        services::inventory::dispatch(&mut f.client, &take).await.unwrap().unwrap();
        let loaded = infinity_storage::dao::items::loading::load_items(&f.db, infinity_storage::dao::items::loading::ItemQuery::Id(item)).await.unwrap();
        assert_eq!(loaded[0].owner_id, primary.0);
        assert_eq!(loaded[0].location_id, primary.1);
        assert!(services::crimewatch::control::snapshot(&f.db, primary.0).await.unwrap().suspect.is_none());
        let fulcrum = f.sde.map.stations().find(|s| f.sde.facwar.can_enlist_at_station(&f.sde.map, &f.sde.npc_corporations, s.station_id, FACTION_GURISTAS)
            && f.sde.facwar.can_enlist_at_station(&f.sde.map, &f.sde.npc_corporations, s.station_id, FACTION_ANGEL_CARTEL)).unwrap().station_id;
        services::clones::policy::check_station_access_tx(&f.db, &f.sde, pirate.0, fulcrum).await.unwrap();
        let Err(CallError::User { msg, dict }) = services::clones::policy::check_station_access_tx(&f.db, &f.sde, primary.0, fulcrum).await else { panic!("nonpirate Fulcrum refusal") };
        assert_eq!(msg, infinity_core::messages::clones::MSG_NOT_IN_RIGHT_MILITIA_UNABLE_TO_USE_SERVICE);
        assert_eq!(dict, vec![("stationName".into(),Value::tuple([Value::Int(UE_LOCID),Value::Int(fulcrum)]))]);
    }).await;
    f.client.session.apply(vec![("charid",Value::Int(primary.0)),("shipid",Value::Int(primary.1))]);
    if let Some(ship) = lost_ship { fixture::cleanup_loss_debris(&f.db, ship, Some((&f.world,f.system))).await.unwrap(); }
    for character in std::iter::once(primary.0).chain(enemy_owner) {
        services::crimewatch::control::clear(&f.db, &f.world, character).await.unwrap();
    }
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
