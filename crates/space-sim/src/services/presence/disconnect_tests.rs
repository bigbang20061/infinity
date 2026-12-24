//! Dedicated-database player flows through character selection and client departure.
//! GM commands supply deterministic short combat deadlines and a tackle fixture;
//! no existing rows are corrupted or checkpoint internals replaced.
use std::sync::Arc;
use marshal::Value;
use infinity_core::consts::{TYPE_CAPSULE, dogma::ATTR_WARP_SCRAMBLE_STATUS};
use infinity_service::call::Call;
use infinity_storage::dao::{characters, items};
use crate::{client::Client, db::Db, space::World};
use crate::services::tests::{connected_client, fixture::{create_ship, cleanup_ship, ShipFixture, ShipLocation}};

struct Rig { db: Db, world: Arc<World>, sde: Arc<infinity_sde::Sde>, ship: ShipFixture, system: i64 }
impl Rig {
    async fn new() -> Self {
        let _ = tracing_subscriber::fmt().with_max_level(tracing::Level::WARN).with_test_writer().try_init();
        let mut game = infinity_config::game::GameConfig::default();
        game.safe_logoff.abrupt_disconnect_seconds = 2;
        game.safe_logoff.countdown_seconds = 1;
        assert_eq!(crate::tests::init_config_with(game).safe_logoff.abrupt_disconnect_seconds, 2,
            "run each ignored exact in its own dedicated-database process");
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let sde = crate::tests::shared_sde(&db).await;
        let location = sde.map.systems().find(|row| row.constellation_id.is_some() && row.region_id.is_some()
            && sde.map.is_public_system(row.solar_system_id)).unwrap();
        let (system, constellation, region) = (location.solar_system_id, location.constellation_id.unwrap(), location.region_id.unwrap());
        let hull = sde.types.iter().find(|kind| kind.published == Some(true)
            && kind.category_id == Some(infinity_core::consts::CATEGORY_SHIP) && kind.type_id != TYPE_CAPSULE
            && kind.radius.is_some_and(|radius| radius < 50.0)
            && crate::services::ship::fitted_warp_factor(
                &crate::services::fit::Fit::for_space_type(sde.clone(), kind.type_id, vec![]), infinity_dogma::Key::Ship).is_ok())
            .expect("published small non-capsule hull with normal warp").type_id;
        let ship = create_ship(&db, hull, ShipLocation::Space { system }, &[]).await.unwrap();
        db.execute("UPDATE game.characters SET constellation_id=$2, region_id=$3 WHERE character_id=$1",
            &[&ship.character, &constellation, &region]).await.unwrap();
        items::ship::position(&db, ship.ship, system, [1.0e15, 0.0, 0.0]).await.unwrap();
        let world = World::new(db.clone(), sde.clone(), 0);
        crate::services::tests::fixture::organization_content(&db, &sde, &world).await;
        Self { db, world, sde, ship, system }
    }
    async fn login(&self, sid: i64, stop: bool) -> (Client, tokio::net::TcpStream) {
        let login = crate::handshake::Login { user_id: self.ship.account, user_name: "disconnect-fixture".into(),
            role: 0, client_id: sid, session_id: sid, language_id: "EN".into() };
        let (_, peer, mut client) = connected_client(self.db.clone(), self.sde.clone(), self.world.clone(),
            Arc::new(infinity_config::Config::default()), login).await;
        client.change_session(vec![("userid", Value::Int(self.ship.account)), ("role", Value::Int(0)),
            ("languageID", Value::str("EN")), ("userType", Value::Int(20))]);
        let args = [Value::Int(self.ship.character)];
        crate::services::charsel::dispatch(&mut client, &Call { request: None, service: "charUnboundMgr",
            method: "SelectCharacterID", args: &args, kwargs: &Value::None, bound: false, bind_params: None }).await.unwrap();
        if stop {
            crate::services::dispatch(&mut client, &Call { request: None, service: "beyonce", method: "CmdStop",
                args: &[], kwargs: &Value::None, bound: false, bind_params: None }).await.unwrap();
            assert!(self.world.after(self.system, 1100).await);
        }
        (client, peer)
    }
    async fn present(&self) -> bool { self.world.ball(self.system, self.ship.ship).await.is_some() }
    async fn wait_departure(&self) {
        for _ in 0..240 {
            if !self.present().await { return; }
            assert!(self.world.after(self.system, 250).await);
        }
        let ship = self.ship.ship;
        let state = self.world.with(self.system, move |s| (
            s.ball(ship).map(|b| (b.type_id, b.mode, b.effect_stamp, b.pos, b.vel,
                b.mass, b.agility, b.max_vel, b.warp.length)),
            s.persistent_generation(ship), s.combat_membership_generation(ship), s.combat_phase(ship),
        )).await;
        panic!("retained ship failed to complete departure: {state:?}");
    }
    async fn wound(&self) -> (f64, f64, f64) {
        let ship = self.ship.ship;
        let step = self.world.with(self.system, move |s| s.combat_health_scalars(ship).unwrap().0[0] / 4.0).await.unwrap().max(1.0);
        for _ in 0..32 {
            let facts = self.world.with(self.system, move |s| s.prepare_combat_source(
                ship, None, None, None, infinity_service::facts::FactOrigin::Gm,
                crate::space::targeting::next_generation(), 1, 1, |_| true)).await.unwrap().unwrap();
            let hit = crate::services::combat::damage::apply_damage_guarded(&self.db, &self.world, self.system, ship,
                [step, 0.0, 0.0, 0.0], crate::services::combat::damage::DamageSource {
                    facts: Some(facts), force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() }, false, |_| true).await.unwrap().unwrap();
            assert!(!hit.lethal);
            let condition = self.world.with(self.system, move |s| s.ship_condition(ship)).await.unwrap().unwrap();
            if condition.1 > 0.0 { return condition; }
        }
        panic!("real accepted hits did not damage the retained hull");
    }
    async fn cleanup(self) {
        if let Some(selected) = characters::selection::ship_id(&self.db, self.ship.character).await.unwrap() {
            self.world.remove_ball(self.system, selected).await;
        }
        crate::services::tests::fixture::cleanup_loss_debris(&self.db, self.ship.ship, Some((&self.world, self.system))).await.unwrap();
        let ship = self.ship.ship;
        self.db.transaction(|tx, _: &mut ()| Box::pin(async move {
            let kills: Vec<i64> = tx.query("SELECT kill_id FROM game.killmails WHERE victim_item_id=$1", &[&ship]).await?
                .iter().map(|row| row.get("kill_id")).collect();
            crate::services::tests::fixture::cleanup_killmail_rewards(tx, &kills).await?;
            tx.execute("DELETE FROM game.map_events WHERE source=$1 AND source_id=ANY($2)",
                &[&(infinity_storage::dao::map_telemetry::EventSource::Killmail as i16), &kills]).await?;
            tx.execute("DELETE FROM game.killmails WHERE kill_id=ANY($1)", &[&kills]).await?;
            crate::services::tests::fixture::cleanup_recovery(tx, self.ship.character).await?;
            Ok::<_, infinity_storage::Error>(())
        }), |(), ()| async move { Ok(()) }).await.unwrap();
        cleanup_ship(&self.db, Some(&self.world), self.ship).await.unwrap();
    }
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run --ignored --exact in its own process"]
async fn emergency_warp_checkpoints_final_position_and_completed_safe_logoff_stays_immediate() {
    let rig = Rig::new().await;
    let result = crate::tests::catch_scenario(async {
        let (mut client, peer) = rig.login(1, true).await;
        let ship = rig.ship.ship;
        use infinity_core::consts::dogma::{ATTR_CAPACITOR_CAPACITY, ATTR_WARP_CAPACITOR_NEED};
        crate::services::effects::tests::fixture::gm_value(&mut client, ship, ATTR_CAPACITOR_CAPACITY, 0.0).await;
        crate::services::effects::tests::fixture::gm_value(&mut client, ship, ATTR_WARP_CAPACITOR_NEED, 1.0).await;
        let (capacity, coefficient, mass) = rig.world.with(rig.system, move |s| {
            let (capacity, coefficient) = s.with_combat_fit(ship, |fit, key, _|
                (fit.dogma.value(key, ATTR_CAPACITOR_CAPACITY), fit.dogma.value(key, ATTR_WARP_CAPACITOR_NEED))).unwrap();
            (capacity, coefficient, s.ball(ship).unwrap().mass)
        }).await.unwrap();
        // Positive-distance normal warp needs charge, but zero capacity cannot
        // supply or regenerate any; only the emergency waiver can finish it.
        assert_eq!(capacity, 0.0);
        assert!(coefficient > 0.0 && mass > 0.0);
        let origin = rig.world.ball(rig.system, ship).await.unwrap().pos;
        client.leave_world().await.unwrap();
        assert!(!rig.world.is_online(rig.ship.character));
        drop(client); drop(peer);
        assert!(rig.present().await, "disconnect must not remove the hull immediately");
        rig.wait_departure().await;
        let saved = items::social::position(&rig.db, rig.ship.character).await.unwrap().unwrap();
        let position = [saved.x, saved.y, saved.z];
        assert!(crate::space::dist(origin, position) > 999_000_000.0, "a real emergency warp must finish before withdrawal");
        assert!(!rig.world.is_online(rig.ship.character));
        let (mut client, peer) = rig.login(2, true).await;
        let binding = client.binding.clone().unwrap();
        let expected = rig.world.online_session(rig.ship.character).unwrap();
        assert!(rig.world.start_safe_logoff(binding.clone(), expected, 1).await.unwrap().is_empty());
        let mut ready = None;
        for _ in 0..50 {
            ready = binding.safe_logoff_ticket(1);
            if ready.is_some() { break; }
            assert!(rig.world.after(rig.system, 100).await);
        }
        let ticket = ready.expect("safe-logoff actor deadline did not complete");
        let registration = crate::live_sessions::register(rig.ship.account, true).unwrap();
        client.finish_safe_logoff_for_test(&registration, ticket.generation).await;
        assert!(!rig.present().await);
        let saved_again = items::social::position(&rig.db, rig.ship.character).await.unwrap().unwrap();
        assert_eq!([saved_again.x, saved_again.y, saved_again.z], position);
        drop(binding); drop(client); drop(peer);
    }).await;
    rig.cleanup().await;
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run --ignored --exact in its own process"]
async fn tackled_disconnect_preserves_damage_and_refreshing_npc_timer_extends_retention() {
    let rig = Rig::new().await;
    let result = crate::tests::catch_scenario(async {
        let (mut client, peer) = rig.login(10, true).await;
        let ship = rig.ship.ship;
        crate::services::effects::tests::fixture::gm_value(&mut client, ship, ATTR_WARP_SCRAMBLE_STATUS, 1.0).await;
        let origin = rig.world.ball(rig.system, ship).await.unwrap().pos;
        use crate::services::crimewatch::control::{set_timer, TimerChange, TimerKind};
        for kind in [TimerKind::Pvp, TimerKind::Weapons] {
            set_timer(&rig.db, &rig.world, rig.ship.character, TimerChange { kind, duration_ms: 3000 }).await.unwrap();
        }
        client.leave_world().await.unwrap(); drop(client); drop(peer);
        assert!(rig.world.after(rig.system, 1500).await);
        set_timer(&rig.db, &rig.world, rig.ship.character,
            TimerChange { kind: TimerKind::Npc, duration_ms: 5000 }).await.unwrap();
        let condition = rig.wound().await;
        assert!(rig.world.after(rig.system, 2500).await);
        let current = rig.world.ball(rig.system, ship).await.expect("new NPC contact must outlive the original grace and PVP deadlines");
        assert_eq!(current.pos, origin, "tackle must survive outgoing-activity cleanup");
        assert_ne!(current.mode, crate::space::MODE_WARP);
        assert!(rig.world.with(rig.system, move |s| s.ship_condition(ship)).await.unwrap().unwrap().1 >= condition.1);
        rig.wait_departure().await;
        let rows = items::dogma::overrides(&rig.db, ship).await.unwrap();
        assert_eq!(rows.iter().find(|row| row.attribute_id == infinity_core::consts::dogma::ATTR_ARMOR_DAMAGE).unwrap().value, condition.1);
    }).await;
    crate::services::crimewatch::control::clear(&rig.db, &rig.world, rig.ship.character).await.unwrap();
    rig.cleanup().await;
    result.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE; run --ignored --exact in its own process"]
async fn reconnect_selects_same_live_damaged_hull_without_cloak_or_late_withdrawal() {
    let rig = Rig::new().await;
    let result = crate::tests::catch_scenario(async {
        let home = rig.sde.map.stations().find(|station| station.solar_system_id.is_some()
            && station.constellation_id.is_some() && station.region_id.is_some()).unwrap().station_id;
        rig.db.execute("UPDATE game.characters SET home_station_id=$2 WHERE character_id=$1",
            &[&rig.ship.character, &home]).await.unwrap();
        assert_eq!(infinity_social::character::home_station::home(&rig.db, &rig.sde, rig.ship.character)
            .await.unwrap().station_id, home);
        let (mut client, peer) = rig.login(20, true).await;
        let ship = rig.ship.ship;
        crate::services::effects::tests::fixture::gm_value(&mut client, ship, ATTR_WARP_SCRAMBLE_STATUS, 1.0).await;
        rig.world.self_destruct(client.binding.clone().unwrap(),
            rig.world.online_session(rig.ship.character).unwrap(), false).await.unwrap();
        client.leave_world().await.unwrap(); drop(client); drop(peer);
        rig.wound().await;
        let before = rig.world.with(rig.system, move |s| (s.persistent_generation(ship), s.ball(ship).unwrap().pos,
            s.ship_condition(ship).unwrap())).await.unwrap();
        let (mut client, peer) = rig.login(21, false).await;
        let after = rig.world.with(rig.system, move |s| (s.persistent_generation(ship), s.ball(ship).unwrap().pos,
            s.ship_condition(ship).unwrap(), s.ball(ship).unwrap().cloak, s.pilots().filter(|ball| ball.id == ship).count())).await.unwrap();
        assert_eq!(before.0, after.0, "reconnect must not create a new actor hull incarnation");
        assert_eq!(before.1, after.1);
        assert_eq!(before.2.1, after.2.1);
        assert_eq!(before.2.2, after.2.2);
        let character = rig.ship.character;
        assert!(rig.world.with(rig.system, move |s| s.safe_logoff_actor_conditions(character, ship))
            .await.unwrap().contains(&infinity_core::messages::safe_logoff::CONDITION_SELF_DESTRUCT));
        rig.world.self_destruct(client.binding.clone().unwrap(),
            rig.world.online_session(character).unwrap(), true).await.unwrap();
        assert_eq!((after.3, after.4), (0, 1));
        assert_eq!(characters::selection::ship_id(&rig.db, rig.ship.character).await.unwrap(), Some(ship));
        assert!(rig.world.after(rig.system, 3000).await);
        assert!(rig.present().await, "the old timer must not withdraw a reconnected pilot");
        assert_eq!(rig.world.online_session(rig.ship.character).unwrap().session_id, client.session.sid);
        // Lose the disconnected original hull through the real loss authority,
        // then select the already-published capsule rather than cold-duplicating it.
        use crate::services::crimewatch::control::{set_timer, TimerChange, TimerKind};
        set_timer(&rig.db, &rig.world, character, TimerChange { kind: TimerKind::Npc, duration_ms: 5000 }).await.unwrap();
        client.leave_world().await.unwrap(); drop(client); drop(peer);
        let loss = crate::services::combat::damage::apply_damage_guarded(&rig.db, &rig.world, rig.system, ship,
            [0.0; 4], crate::services::combat::damage::DamageSource {
                force_origin: Some(infinity_service::facts::FactOrigin::Gm), ..Default::default() }, true, |_| true).await.unwrap().unwrap();
        assert!(loss.lethal);
        let capsule = characters::selection::ship_id(&rig.db, character).await.unwrap().unwrap();
        assert_ne!(capsule, ship);
        assert!(rig.world.ball(rig.system, ship).await.is_none());
        let live = rig.world.ball(rig.system, capsule).await.expect("committed loss must publish its real capsule");
        assert_eq!(live.type_id, TYPE_CAPSULE);
        let generation = rig.world.with(rig.system, move |s| s.persistent_generation(capsule)).await.unwrap();
        let (mut client, peer) = rig.login(22, false).await;
        assert_eq!(client.session.int("shipid"), Some(capsule));
        assert_eq!(rig.world.with(rig.system, move |s| s.persistent_generation(capsule)).await.unwrap(), generation);
        assert_eq!(rig.world.with(rig.system, move |s| s.pilots().filter(|ball| ball.char_id == Some(character)).count()).await.unwrap(), 1);
        assert_eq!(rig.world.ball(rig.system, capsule).await.unwrap().cloak, 0);
        crate::services::dispatch(&mut client, &Call { request: None, service: "beyonce", method: "CmdStop",
            args: &[], kwargs: &Value::None, bound: false, bind_params: None }).await.unwrap();
        assert!(rig.world.after(rig.system, 6000).await);
        assert!(rig.world.ball(rig.system, capsule).await.is_some(), "neither old hull nor successor timer may withdraw the new session");
        assert_eq!(rig.world.online_session(character).unwrap().session_id, client.session.sid);
        drop(client); drop(peer);
    }).await;
    rig.cleanup().await;
    result.unwrap();
}
