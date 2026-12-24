//! Shared real-player ESS fixture, native calls and exact owned-row teardown.
//! Uses the combat ship fixture and real SDE; seeded systems not owned by this
//! fixture are never removed. Each exact scenario needs a fresh ESS test database.
use std::{collections::BTreeSet, time::Duration};
use crate::{db::Db, services::{self, drones::tests::fixture::Fixture as ShipFixture, tests::fixture as shared}};
use infinity_core::{isk::IskAmount, time::{filetime_now, filetime_ticks_from_seconds}};
use infinity_service::call::{Call, CallResult};
use infinity_storage::dao::ess::{systems::{self, Row}, contributions};
use marshal::Value;

pub(super) const WAIT: Duration = Duration::from_secs(120);
const FIRST_DEADLINE_SECONDS: i64 = 60;
pub(super) struct Fixture {
    pub f: ShipFixture,
    pub system: i64,
    pub notices: tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>,
    pub corporation: i64,
    pub other: Option<i64>,
}

impl Fixture {
    pub async fn new() -> Self { Self::new_with_autopay_delay(FIRST_DEADLINE_SECONDS).await }

    pub async fn new_with_autopay_delay(seconds: i64) -> Self {
        let mut f = ShipFixture::real_system().await;
        let existing: BTreeSet<_> = systems::list(&f.db).await.unwrap().iter().map(|r| r.solar_system_id).collect();
        let system = *f.sde.ess.systems().iter().find(|id| !existing.contains(id))
            .expect("fresh ESS database must contain an uninitialized eligible system");
        let now = filetime_now();
        let cfg = &infinity_config::game().ess;
        let first = now + filetime_ticks_from_seconds(seconds);
        let row = Row {
            solar_system_id: system, ess_item_id: 0, dbs_output_ppm: cfg.equilibrium_ppm,
            beacon_item_id: None, gate_item_id: None, unlocker_char_id: None,
            main_bank_isk: IskAmount::ZERO, reserve_bank_isk: IskAmount::ZERO,
            cycle_id: 0, cycle_started_at: first - filetime_ticks_from_seconds(cfg.autopayment_interval_seconds), next_autopay_at: first,
            dbs_period_id: 0, dbs_period_started_at: first - filetime_ticks_from_seconds(cfg.time_interval_seconds), next_dbs_at: first,
            period_bounty_cents: 0, last_activity_at: now, reserve_pulses_total: 0,
            reserve_pulses_remaining: 0, reserve_last_pulse_at: None, reserve_active_links: 0,
            vault_open: false, revision: 0,
        };
        assert!(systems::insert(&f.db, &row).await.unwrap());
        super::super::initialize::run(&f.db, &f.sde).await.unwrap();
        let mut content = infinity_config::Config::load(crate::progress::mining_record_size()).expect("loading ESS test content configuration");
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        content.lua.scripts_dir = root.join("lua").to_string_lossy().into_owned();
        shared::start_content_host(&content, &f.db, &f.sde, &f.world).await;
        f.world.system(system).await.unwrap();
        let old_ship = f.ship;
        f.world.remove_ball(f.system, old_ship).await;
        let (tx, notices) = tokio::sync::mpsc::unbounded_channel();
        f.world.register_pilot(f.owner, tx.clone());
        f.client.binding = None;
        f.client.binding = Some(f.world.bind_pilot(f.owner, tx, None, None).unwrap());
        let hull = f.sde.types.iter().find(|ty| ty.published == Some(true)
            && f.sde.typelists.contains(infinity_core::consts::ess::LINKABLE_TYPES_LIST,
                ty.type_id, ty.group_id, ty.category_id)
            && [infinity_core::consts::dogma::ATTR_SIGNATURE_RADIUS, infinity_core::consts::dogma::ATTR_AGILITY,
                infinity_core::consts::dogma::ATTR_MAX_VELOCITY, infinity_core::consts::dogma::ATTR_MASS]
                .iter().all(|attr| ty.fit_attribute(*attr).is_some_and(|value| value.is_finite() && value > 0.0)))
            .expect("resident ESS-linkable hull").type_id;
        let owner = f.owner;
        let ship = f.db.transaction(|tx, _: &mut ()| Box::pin(async move {
            let ship = infinity_storage::dao::items::creation::positioned(tx, hull, owner, system, [0.0; 3]).await?;
            infinity_storage::dao::characters::selection::set_ship(tx, owner, ship).await?;
            Ok::<_, infinity_storage::Error>(ship)
        }), |ship, ()| async move { Ok(ship) }).await.unwrap();
        let root = infinity_storage::dao::items::space_ships::FreeShip {
            item_id: ship, type_id: hull, owner_id: owner, corporation_id: 1, alliance_id: -1, pos: [0.0; 3],
        };
        let prepared = crate::services::ship::balls::piloted(&f.db, f.sde.clone(), &root, owner, 0.0).await.unwrap();
        f.world.with(system, move |s| prepared.install(s, |s, ball| s.add_ship(ball))).await.unwrap();
        shared::bind_cold(&f.world, system, hull, &[(owner, ship)]).await;
        f.ship = ship;
        f.system = system;
        let home = f.sde.map.system(system).unwrap();
        infinity_storage::dao::characters::ship::location(&f.db, f.owner, system, home.constellation_id.unwrap(), home.region_id.unwrap()).await.unwrap();
        f.client.session.apply(vec![("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system)),
            ("shipid", Value::Int(ship)), ("userid", Value::Int(f.account))]);
        f.client.login.user_id = f.account;
        let station = f.sde.map.stations().next().unwrap().station_id;
        let corporation = shared::create_corporation(&f.db, f.owner, station).await.unwrap();
        shared::assign_corporation(&f.db, f.owner, corporation, 0).await.unwrap();
        f.db.execute("UPDATE game.corporations SET tax_rate=0.1 WHERE corporation_id=$1", &[&corporation]).await.unwrap();
        f.client.session.apply(vec![("corpid", Value::Int(corporation))]);
        f.world.set_online_session(f.owner, infinity_core::session::OnlineSession::from_session(&f.client.session));
        f.db.execute("INSERT INTO game.corp_wallets (corporation_id,account_key,balance) VALUES ($1,$2,0) ON CONFLICT DO NOTHING", &[&corporation, &infinity_core::consts::ACCOUNT_CASH]).await.unwrap();
        Self { f, system, notices, corporation, other: None }
    }

    pub async fn row(&self) -> Row { systems::read(&self.f.db, self.system).await.unwrap().unwrap() }

    pub async fn pool(&self, character: i64, system: i64, amount: i128) {
        self.f.world.system(system).await.unwrap();
        let at = filetime_now() - infinity_core::consts::FILETIME_DAY;
        self.f.world.with(system, move |actor| actor.add_npc_bounty(character, 42,
            IskAmount::from_cents(amount).unwrap(), crate::npc_security::FrozenMultiplier::new(1.0).unwrap(), at))
            .await.unwrap().unwrap();
    }

    pub async fn settle(&self, character: i64) {
        self.f.world.flush_positions().await.unwrap();
        let pools = crate::dao::npc_bounties::for_character(&self.f.db, character).await.unwrap();
        assert!(!pools.is_empty());
        crate::services::bounty::npc::settle_due(&self.f.db, &self.f.world,
            (character, pools[0].batch.started_at), filetime_now()).await.unwrap();
        assert!(crate::dao::npc_bounties::for_character(&self.f.db, character).await.unwrap().is_empty());
    }

    pub async fn rpc(&mut self, service: &str, method: &str, args: &[Value]) -> Value {
        rpc(&mut self.f.client, service, method, args).await.unwrap()
    }

    pub async fn next_notice(&mut self, name: &str) -> Vec<Value> {
        tokio::time::timeout(WAIT, async {
            loop {
                let (event, args) = self.notices.recv().await.expect("live pilot notification channel");
                capture("notification", "", &event, &args, None);
                if event == name {
                    let wire = Value::tuple(args.clone());
                    roundtrip(&wire);
                    return args;
                }
            }
        }).await.expect("committed ESS notification")
    }

    pub async fn cleanup(self) {
        let system = self.system;
        let owner = self.f.owner;
        let others: Vec<_> = self.other.into_iter().collect();
        let mut members = vec![owner];
        members.extend(others);
        self.f.db.transaction(|tx, _: &mut ()| {
            let members = members.clone();
            Box::pin(async move {
                tx.execute("DELETE FROM game.jobs WHERE kind IN ('ess.autopay','ess.dbs','ess.reserve') AND (payload::jsonb->>'system')::bigint=$1", &[&system]).await?;
                tx.execute("DELETE FROM game.ess_autopay_history WHERE solar_system_id=$1", &[&system]).await?;
                tx.execute("DELETE FROM game.ess_bank_thefts WHERE solar_system_id=$1", &[&system]).await?;
                tx.execute("DELETE FROM game.ess_main_bank_contributions WHERE solar_system_id=$1", &[&system]).await?;
                tx.execute("DELETE FROM game.ess_systems WHERE solar_system_id=$1", &[&system]).await?;
                tx.execute("DELETE FROM game.jobs WHERE kind='npc.bounty.payout' AND (payload::jsonb->>'character_id')::bigint=ANY($1)", &[&members]).await?;
                tx.execute("DELETE FROM game.npc_bounty_pools WHERE character_id=ANY($1)", &[&members]).await?;
                Ok::<_, infinity_storage::Error>(())
            })
        }, |(), ()| async move { Ok(()) }).await.unwrap();
        shared::cleanup_corporation(&self.f.db, self.corporation, &members, 0).await.unwrap();
        self.f.cleanup().await;
    }
}

pub(super) async fn rpc(client: &mut crate::client::Client, service: &str, method: &str, args: &[Value]) -> CallResult {
    let kwargs = Value::Dict(vec![]);
    let call = Call { request: None, service, method, args, kwargs: &kwargs, bound: false, bind_params: None };
    let result = services::dispatch(client, &call).await;
    match &result {
        Ok(value) => {
            capture("service_result", service, method, args, Some(value));
            roundtrip(value);
        }
        Err(infinity_service::call::CallError::User { msg, dict }) => {
            let encoded = infinity_service::values::user_error(msg, dict.clone());
            capture("service_error", service, method, args, Some(&encoded));
            roundtrip(&encoded);
        }
        Err(_) => {}
    }
    result
}

pub(super) fn capture(kind: &str, service: &str, method: &str, args: &[Value], value: Option<&Value>) {
    if std::env::var_os("INFINITY_ESS_NATIVE_CAPTURE").is_none() { return; }
    let mut row = serde_json::json!({"kind": kind, "args_hex": infinity_core::hash::hex_bytes(&marshal::dumps(&Value::Tuple(args.to_vec())))});
    if kind == "notification" { row["event"] = serde_json::json!(method); }
    else {
        row["service"] = serde_json::json!(service);
        row["method"] = serde_json::json!(method);
        row[if kind == "service_error" { "error_hex" } else { "reply_hex" }] =
            serde_json::json!(infinity_core::hash::hex_bytes(&marshal::dumps(value.unwrap())));
    }
    println!("ESS_NATIVE_CAPTURE {row}");
}

pub(super) fn roundtrip(value: &Value) { assert_eq!(marshal::loads(&marshal::dumps(value)).unwrap(), *value); }
pub(super) fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value.get(key).unwrap_or_else(|| panic!("missing ESS field {key}"))
}
pub(super) fn entry(value: &Value, key: i64) -> &Value {
    let Value::Dict(entries) = value else { panic!("expected integer-key dictionary") };
    &entries.iter().find(|(k, _)| *k == Value::Int(key)).expect("system in cache").1
}
pub(super) async fn balance(db: &Db, character: i64) -> IskAmount {
    let row = db.query_one("SELECT balance::text AS balance FROM game.characters WHERE character_id=$1", &[&character]).await.unwrap();
    IskAmount::parse_decimal(row.get("balance")).unwrap()
}
pub(super) async fn corporate_balance(db: &Db, corporation: i64) -> IskAmount {
    let row = db.query_one("SELECT balance::text AS balance FROM game.corp_wallets WHERE corporation_id=$1 AND account_key=$2", &[&corporation, &infinity_core::consts::ACCOUNT_CASH]).await.unwrap();
    IskAmount::parse_decimal(row.get("balance")).unwrap()
}
pub(super) async fn contributions_total(f: &Fixture, row: &Row) -> i128 {
    contributions::list(&f.f.db, f.system, row.cycle_id).await.unwrap().iter().map(|r| r.amount.cents()).sum()
}
