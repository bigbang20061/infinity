//! Player-visible ESS settlement, scheduler recovery and native wire contracts.
//! Real dedicated-database scenarios use the existing combat/organization
//! fixtures. They do not fabricate thefts or mutate already initialized banks.
mod fixture;
mod scheduler;
mod geography;
mod heists;

use fixture::*;
use infinity_config::ess::{BASIS_POINTS, OUTPUT_SCALE};
use marshal::Value;

#[tokio::test]
#[ignore = "requires fresh dedicated INFINITY_TEST_DATABASE_URL with real SDE and external flock; run exact in its own process"]
async fn npc_pool_scales_splits_and_updates_live_consumers() {
    let mut f = Fixture::new().await;
    let result = crate::tests::catch_scenario(async {
        let cfg = &infinity_config::game().ess;
        let baseline = f.row().await;
        let base = 100_000_003_i128;
        let non_ess = f.f.sde.map.systems().find(|s| f.f.sde.ess.systems().binary_search(&s.solar_system_id).is_err()).unwrap().solar_system_id;
        let outside = 20_000_000_i128;
        f.pool(f.f.owner, f.system, base).await;
        f.pool(f.f.owner, non_ess, outside).await;
        assert_eq!(balance(&f.f.db, f.f.owner).await.cents(), 0);
        f.settle(f.f.owner).await;
        let row = f.row().await;
        let gross = infinity_core::isk::IskAmount::from_cents(base).unwrap()
            .checked_mul_ratio(cfg.equilibrium_ppm as u128, OUTPUT_SCALE as u128).unwrap().cents();
        let direct = gross * i128::from(cfg.direct_basis_points) / i128::from(BASIS_POINTS);
        let reserve = gross * i128::from(cfg.reserve_basis_points) / i128::from(BASIS_POINTS);
        let main = gross - direct - reserve;
        assert_eq!(row.main_bank_isk.cents(), main);
        assert_eq!(row.reserve_bank_isk.cents(), reserve);
        assert_eq!(row.period_bounty_cents, base, "pressure uses pre-DBS settled bounty");
        assert_eq!(contributions_total(&f, &row).await, main);
        let personal = balance(&f.f.db, f.f.owner).await.cents();
        let corporate = corporate_balance(&f.f.db, f.corporation).await.cents();
        assert!(corporate > 0, "both real reward legs use the existing current-corporation tax path");
        assert_eq!(personal + corporate, direct + outside);
        assert_eq!(personal + corporate + main + reserve, gross + outside);
        assert!(infinity_storage::dao::ess::systems::read(&f.f.db, non_ess).await.unwrap().is_none());

        let data = f.rpc("essMgr", "GetDataForClientSolarSystem", &[]).await;
        assert_eq!(field(&data, "essID"), &Value::Int(row.ess_item_id));
        assert_eq!(field(&data, "beaconID"), &row.beacon_item_id.map(Value::Int).unwrap());
        assert_eq!(field(&data, "mainBankLink"), &Value::Dict(vec![]));
        assert_eq!(field(&data, "mainValue"), &Value::Float(row.main_bank_isk.wire_isk()));
        assert_eq!(field(&data, "reserveValue"), &Value::Float(row.reserve_bank_isk.wire_isk()));
        assert_eq!(field(&data, "lastAutopayment"), &Value::Int(baseline.cycle_started_at));
        assert_eq!(field(&data, "nextScheduledAutopayment"), &Value::Int(row.next_autopay_at));
        assert!(row.next_autopay_at > row.cycle_started_at);
        let fraction = (row.next_autopay_at - infinity_core::time::filetime_now()) as f64 / (row.next_autopay_at - row.cycle_started_at) as f64;
        assert!(fraction.is_finite());
        assert_eq!(f.rpc("dynamicBountyMgr", "GetOutputForClientSolarSystem", &[]).await,
            Value::tuple([Value::Float(cfg.equilibrium_ppm as f64 / OUTPUT_SCALE as f64), Value::Bool(true)]));
        let map = f.rpc("dynamicResourceCacheMgr", "GetDBSMapData", &[]).await;
        let agency = f.rpc("dynamicResourceCacheMgr", "GetESSAgencyData", &[]).await;
        let Value::Dict(map_rows) = &map else { panic!("map dictionary") };
        let Value::Dict(agency_rows) = &agency else { panic!("agency dictionary") };
        assert_eq!(map_rows.len(), f.f.sde.ess.systems().len());
        assert_eq!(agency_rows.len(), f.f.sde.ess.systems().len());
        for &system in f.f.sde.ess.systems() {
            assert!(matches!(entry(&map, system), Value::Float(_)));
            assert!(matches!(field(entry(&agency, system), "currentOutput"), Value::Float(_)));
        }
        assert_eq!(entry(&map, f.system), &Value::Float(cfg.equilibrium_ppm as f64 / OUTPUT_SCALE as f64));
        assert_eq!(field(entry(&agency, f.system), "mainValue"), field(&data, "mainValue"));
        assert_eq!(field(entry(&agency, f.system), "reserveValue"), field(&data, "reserveValue"));
        assert_eq!(field(entry(&agency, f.system), "vaultOpen"), &Value::Bool(false));
        let notice = f.next_notice("OnSystemESSDataChanged").await;
        assert_eq!(notice, vec![Value::Int(f.system), data]);
        let details = f.rpc("dynamicResourceCacheMgr", "GetESSSystemDetails", &[Value::Int(f.system)]).await;
        assert_eq!(details, Value::dict([
            ("autopaymentWindowState", Value::Int(2)), ("activeLinks", Value::Int(0)),
            ("totalPulses", Value::Int(0)), ("reserveTimeWindowState", Value::Int(0)),
            ("reserveTimeChosen", Value::Int(0)),
        ]));
        let interval = infinity_core::time::filetime_ticks_from_seconds(cfg.autopayment_interval_seconds);
        for (remaining, expected) in [(interval, 0), (interval / 2, 1), (0, 2)] {
            let projected = super::wire::details(&row, row.next_autopay_at - remaining, cfg);
            roundtrip(&projected);
            assert_eq!(field(&projected, "autopaymentWindowState"), &Value::Int(expected));
        }
        assert_eq!(f.rpc("essMgr", "IsClientLinkedToReserveBank", &[]).await, Value::Bool(false));
        for method in ["GetMainBankTheftsForClientSolarSystem", "GetReserveBankTheftsForClientSolarSystem"] {
            assert_eq!(f.rpc("essMgr", method, &[]).await, Value::list([]));
        }
        let settings = f.rpc("dynamicResourceCacheMgr", "GetDynamicResourceSettings", &[]).await;
        let Value::Dict(entries) = &settings else { panic!("settings dictionary") };
        assert_eq!(entries.len(), 17);
        for key in ["minOutput", "maxOutput", "equilibriumValue", "bountiesCut", "mainBankPayRatio", "reserveWindowAccessFactor",
            "reservePayoutExponentLead", "reservePayoutExponentTail", "reservePayoutPaddingValue", "reserveBankMaxPayout",
            "earlyPayoutThresholdFactor", "latePayoutThresholdFactor", "reserveBankTimeAccessFactor"] {
            assert!(matches!(field(&settings, key), Value::Float(v) if v.is_finite()));
        }
        for key in ["timeIntervalSeconds", "autopaymentIntervalSeconds", "bufferTimeSeconds", "reservePulseIntervalSeconds"] {
            assert!(field(&settings, key).as_int().unwrap() > 0);
        }
        for key in ["reserveWindowAccessFactor", "reserveBankTimeAccessFactor"] {
            assert!(field(&settings, key).as_float().unwrap() > 0.0);
        }
        let minimum = field(&settings, "minOutput").as_float().unwrap();
        let maximum = field(&settings, "maxOutput").as_float().unwrap();
        let equilibrium = field(&settings, "equilibriumValue").as_float().unwrap();
        assert!(maximum > minimum);
        assert!(minimum <= equilibrium && equilibrium <= maximum);
        assert!(settings.get("equilibriumOutput").is_none());
        let cut = field(&settings, "bountiesCut").as_float().unwrap();
        let ratio = field(&settings, "mainBankPayRatio").as_float().unwrap();
        assert!((cut - (cfg.main_basis_points + cfg.reserve_basis_points) as f64 / BASIS_POINTS as f64).abs() < f64::EPSILON);
        assert!((ratio - cfg.main_theft_payout_basis_points as f64 / BASIS_POINTS as f64).abs() < f64::EPSILON);
        // Both curve branches used by the real tooltip/controller must remain finite.
        let ceiling = field(&settings, "reserveBankMaxPayout").as_float().unwrap();
        let window = field(&settings, "reserveWindowAccessFactor").as_float().unwrap();
        let total = 4.0;
        let payout_window = total / window;
        assert!(payout_window.is_finite() && payout_window > 0.0);
        for pulse in [1.0_f64, total] {
            let payout = if pulse < payout_window {
                ceiling * (pulse / payout_window).powf(field(&settings, "reservePayoutExponentLead").as_float().unwrap())
            } else {
                ceiling * (payout_window / pulse).powf(field(&settings, "reservePayoutExponentTail").as_float().unwrap())
            } + field(&settings, "reservePayoutPaddingValue").as_float().unwrap();
            assert!(payout.is_finite() && payout > 0.0);
        }
        let kwargs = Value::Dict(vec![]);
        for (service, method) in [
            ("essMgr", "Unknown"),
            ("dynamicResourceCacheMgr", "GetESSSystemDetail"),
            ("other", "AttemptLinkToMainBank"),
        ] {
            let call = infinity_service::call::Call {
                request: None, service, method, args: &[], kwargs: &kwargs,
                bound: false, bind_params: None,
            };
            assert!(super::dispatch(&mut f.f.client, &call).await.is_none());
        }
    }).await;
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
