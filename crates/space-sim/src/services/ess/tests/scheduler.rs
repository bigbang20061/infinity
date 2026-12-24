//! Two-player durable payment and pressure-clock recovery through the real runner.
//! Gross entitlements are checked against actual wallet/tax and autopay records.
//! No theft is attempted here, so the bank equals recorded contributions.
use super::fixture::*;
use infinity_storage::dao::{ess::{contributions, systems}, jobs};
use marshal::Value;

#[tokio::test]
#[ignore = "requires fresh dedicated INFINITY_TEST_DATABASE_URL with real SDE and external flock; run exact in its own process"]
async fn scheduler_restart_pays_contributors_once_and_recovers_dbs() {
    let mut f = Fixture::new().await;
    let mut runner = None;
    let result = crate::tests::catch_scenario(async {
        let (other, _) = f.f.add_pilot().await;
        f.other = Some(other);
        crate::services::tests::fixture::assign_corporation(&f.f.db, other, f.corporation, 0).await.unwrap();
        f.pool(f.f.owner, f.system, 100_000_003).await;
        f.pool(other, f.system, 200_000_007).await;
        f.settle(f.f.owner).await;
        f.settle(other).await;
        let row = f.row().await;
        let shares = contributions::list(&f.f.db, f.system, row.cycle_id).await.unwrap();
        assert_eq!(shares.len(), 2);
        assert_eq!(shares.iter().map(|s| s.amount.cents()).sum::<i128>(), row.main_bank_isk.cents());
        let before: Vec<_> = vec![balance(&f.f.db, f.f.owner).await, balance(&f.f.db, other).await];
        let before_corp = corporate_balance(&f.f.db, f.corporation).await;
        let id = format!("ess.autopay:{}:{}", f.system, row.cycle_id);
        let stale = jobs::lock_job(&f.f.db, &id).await.unwrap().unwrap();
        let ids_before = (row.ess_item_id, row.cycle_started_at, row.next_autopay_at);
        // Startup runs against the same database but a fresh World, as after restart.
        let restarted = crate::space::World::new(f.f.db.clone(), f.f.sde.clone(), 1);
        super::super::initialize::run(&f.f.db, &f.f.sde).await.unwrap();
        let recovered = systems::read(&f.f.db, f.system).await.unwrap().unwrap();
        assert_eq!((recovered.ess_item_id, recovered.cycle_started_at, recovered.next_autopay_at), ids_before);
        restarted.system(f.system).await.unwrap();
        let ball = f.f.world.ball(f.system, f.f.ship).await.unwrap();
        restarted.with(f.system, move |actor| actor.add_ship(ball)).await.unwrap();
        let (sender, notices) = tokio::sync::mpsc::unbounded_channel();
        restarted.register_pilot(f.f.owner, sender);
        f.notices = notices;
        let mut settings = infinity_config::Config::default().scheduler;
        settings.poll_secs = 1;
        let (shutdown, receiver) = tokio::sync::watch::channel(false);
        let task = crate::scheduler::runner::start(f.f.db.clone(), restarted.clone(), super::super::timers::registrations().into(), settings, receiver).unwrap();
        runner = Some((shutdown, task));
        tokio::time::timeout(WAIT, async {
            loop {
                let current = f.row().await;
                if current.cycle_id > row.cycle_id && current.dbs_period_id > row.dbs_period_id { break; }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
        }).await.expect("real scheduler settles both recovered clocks");
        let (shutdown, task) = runner.take().unwrap();
        shutdown.send(true).unwrap();
        task.await.unwrap();
        let paid = f.row().await;
        assert_eq!(paid.main_bank_isk.cents(), 0);
        assert_eq!(paid.reserve_bank_isk, row.reserve_bank_isk);
        assert_eq!(paid.period_bounty_cents, 0);
        assert!(paid.next_autopay_at > infinity_core::time::filetime_now());
        let cfg = &infinity_config::game().ess;
        let target = infinity_core::isk::IskAmount::from_whole_isk(i128::from(cfg.target_daily_bounty_isk)).unwrap().cents();
        let decrease = (row.period_bounty_cents * i128::from(cfg.max_step_down_ppm) / target).min(i128::from(cfg.max_step_down_ppm));
        assert_eq!(paid.dbs_output_ppm, (row.dbs_output_ppm - decrease as i64).clamp(cfg.min_output_ppm, cfg.max_output_ppm));
        let output_notice = f.next_notice("OnSystemDynamicBountyStateChanged").await;
        assert_eq!(output_notice, vec![Value::Int(f.system),
            Value::Float(paid.dbs_output_ppm as f64 / infinity_config::ess::OUTPUT_SCALE as f64)]);
        let bank_notice = f.next_notice("OnSystemESSDataChanged").await;
        assert_eq!(bank_notice, vec![Value::Int(f.system), super::super::wire::data(&paid, &[])]);
        let mut paid_gross = 0_i128;
        let after = [balance(&f.f.db, f.f.owner).await, balance(&f.f.db, other).await];
        for (index, character) in [f.f.owner, other].into_iter().enumerate() {
            let audit = f.f.db.query_one("SELECT gross::text AS gross FROM game.ess_autopay_history WHERE solar_system_id=$1 AND cycle_id=$2 AND character_id=$3", &[&f.system, &row.cycle_id, &character]).await.unwrap();
            let gross = infinity_core::isk::IskAmount::parse_decimal(audit.get("gross")).unwrap();
            assert_eq!(gross, shares.iter().find(|s| s.character_id == character).unwrap().amount);
            assert!(after[index].cents() > before[index].cents());
            paid_gross += gross.cents();
        }
        assert_eq!(paid_gross, row.main_bank_isk.cents());
        assert_eq!((after[0].cents() - before[0].cents()) + (after[1].cents() - before[1].cents())
            + corporate_balance(&f.f.db, f.corporation).await.cents() - before_corp.cents(), paid_gross);
        assert!(contributions::list(&f.f.db, f.system, row.cycle_id).await.unwrap().is_empty());
        let handler = super::super::timers::registrations().into_iter().find(|r| r.kind == stale.kind).unwrap().handler;
        handler(f.f.db.clone(), restarted.clone(), stale).await.unwrap();
        assert_eq!(balance(&f.f.db, f.f.owner).await, after[0]);
        assert_eq!(balance(&f.f.db, other).await, after[1]);
        let count: i64 = f.f.db.query_one("SELECT count(*) AS count FROM game.ess_autopay_history WHERE solar_system_id=$1 AND cycle_id=$2", &[&f.system, &row.cycle_id]).await.unwrap().get("count");
        assert_eq!(count, 2);
        for method in ["GetMainBankTheftsForClientSolarSystem", "GetReserveBankTheftsForClientSolarSystem"] {
            assert_eq!(f.rpc("essMgr", method, &[]).await, Value::list([]), "automatic payments are not thefts");
        }
    }).await;
    if let Some((shutdown, task)) = runner { let _ = shutdown.send(true); task.await.unwrap(); }
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
