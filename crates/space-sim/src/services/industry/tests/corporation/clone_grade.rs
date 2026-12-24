//! Real industry quotes settle once into the payer's exact wallet journal.
use super::*;
use infinity_core::isk::IskAmount;
use infinity_service::subscriptions::{ALPHA, OMEGA};
use infinity_storage::dao::wallets::journal::{self, Period};

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn alpha_industry_quotes_charge_base_surcharge_once_in_exact_payer_ledger() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let (f, facility, prices, _) = fixture(&db, &sde).await;
    let result = crate::tests::catch_scenario(async {
        let (mut c, _peer) = crate::services::tests::client(db.clone(), f.actor).await;
        c.session.apply(vec![("corpid", Value::Int(f.corp)), ("stationid", Value::Int(f.station)), ("solarsystemid2", Value::Int(f.system))]);
        let personal = authorization::locations(&db, &sde, f.actor, f.actor, &facility).await.unwrap().remove(0);
        let act = sde.industry.activity(f.bp, MANUFACTURING).unwrap();
        readiness::prepare_activity(&db, f.actor, act, &personal).await;
        let base = act.materials.iter().map(|(kind, quantity)| prices.get(kind).copied().unwrap_or(0.0) * *quantity as f64).sum::<f64>();
        let policy = &infinity_config::game().industry;
        let tax = (base.round() * policy.npc_facility_tax).round();
        let other = tax + (base.round() * policy.scc_surcharge_rate).round()
            + if sde.map.station(f.station).unwrap().security.unwrap_or(0.0) >= 0.45 { (base.round() * policy.highsec_security_tax).round() } else { 0.0 };
        let omega_cost = (base * policy.system_cost_index).round();
        let alpha_cost = (base * policy.system_cost_index + base * (1.0025 - 1.0)).round();
        assert!(alpha_cost > omega_cost);
        // Missing authority rows retain default Omega; grace is also effective Omega.
        for (grade, grace, payer, key) in [
            (None, None, f.actor, ACCOUNT_CASH),
            (Some(ALPHA), None, f.corp, ACCOUNT_CASH + 1),
            (Some(OMEGA), Some(filetime_now() + infinity_core::consts::FILETIME_DAY), f.actor, ACCOUNT_CASH),
            (Some(OMEGA), Some(filetime_now() - 1), f.corp, ACCOUNT_CASH + 1),
        ] {
            if let Some(grade) = grade {
                db.execute("INSERT INTO game.account_clone_grades (user_id,grade,omega_until,grace_until) VALUES ($1,$2,$3,$4) ON CONFLICT (user_id) DO UPDATE SET grade=EXCLUDED.grade,omega_until=EXCLUDED.omega_until,grace_until=EXCLUDED.grace_until", &[&f.account, &grade, &grace.map(|until| until - infinity_core::consts::FILETIME_DAY), &grace]).await.unwrap();
            }
            let alpha = grade == Some(ALPHA) || grace.is_some_and(|until| until < filetime_now());
            let cost = if alpha { alpha_cost } else { omega_cost };
            let blueprint = item(&db, f.bp, f.actor, f.station, FLAG_HANGAR, 1, true).await;
            readiness::prepare_activity(&db, f.actor, act, &personal).await;
            let mut req = request(f, blueprint, MANUFACTURING, &personal, &personal, payer, key);
            let Value::Dict(fields) = &mut req else { unreachable!() };
            fields.extend([(Value::str("cost"), Value::Float(cost)), (Value::str("tax"), Value::Float(tax))]);
            if alpha {
                let mut stale = req.clone();
                let Value::Dict(fields) = &mut stale else { unreachable!() };
                fields.iter_mut().find(|(key, _)| *key == Value::str("cost")).unwrap().1 = Value::Float(omega_cost);
                let before = fingerprint(&db, f).await;
                let ledger_before = journal::list(&db, payer, Some(key), Period::Since(0)).await.unwrap().len();
                assert!(mechanics::install(&mut c, &stale).await.is_err());
                assert_eq!(fingerprint(&db, f).await, before);
                assert_eq!(journal::list(&db, payer, Some(key), Period::Since(0)).await.unwrap().len(), ledger_before);
            }
            let before = if payer == f.actor { infinity_economy::wallets::balance(&db, payer).await.unwrap() }
                else { infinity_economy::wallets::corp_balance(&db, payer, key).await.unwrap() };
            let args = [req];
            let kwargs = Value::None;
            let call = Call { request: None, service: "industryManager", method: "InstallJob", args: &args, kwargs: &kwargs, bound: false, bind_params: None };
            let id = industry_manager::dispatch(&mut c, &call).await.unwrap().unwrap().as_int().unwrap();
            let job = industry_dao::job(&db, id).await.unwrap().unwrap();
            let expected = IskAmount::from_isk(cost + other).unwrap();
            assert_eq!(job.cost, expected.wire_isk());
            let after = if payer == f.actor { infinity_economy::wallets::balance(&db, payer).await.unwrap() }
                else { infinity_economy::wallets::corp_balance(&db, payer, key).await.unwrap() };
            assert_eq!(before.checked_sub(after), Some(expected));
            let rows = journal::list(&db, payer, Some(key), Period::Since(0)).await.unwrap();
            let matching: Vec<_> = rows.iter().filter(|row| row.reference_id == id).collect();
            assert_eq!(matching.len(), 1);
            assert_eq!(matching[0].amount, expected.checked_neg().unwrap());
            assert_eq!(matching[0].balance, after.decimal());
            let args = [Value::Int(id), Value::Int(f.system)];
            let cancel = Call { method: "CancelJob", args: &args, ..call };
            industry_manager::dispatch(&mut c, &cancel).await.unwrap().unwrap();
        }
    }).await;
    cleanup(&db, f).await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
