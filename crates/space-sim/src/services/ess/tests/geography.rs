//! Four-quadrant reserve-key reads and authoritative write refusal semantics.
//! Player assets, both wallets, bank state and live session remain unchanged.
use super::fixture::*;
use infinity_service::call::{Call, CallError};
use marshal::Value;

#[tokio::test]
#[ignore = "requires fresh dedicated INFINITY_TEST_DATABASE_URL with real SDE and external flock; run exact in its own process"]
async fn quadrant_keys_non_ess_and_write_refusals_preserve_assets() {
    let mut f = Fixture::new().await;
    let result = crate::tests::catch_scenario(async {
        // Select an enabled system anywhere in each authored quadrant; a named
        // region can have no enabled sovereign systems in the current dataset.
        let policy: serde_json::Value = serde_json::from_str(include_str!("../../../../content/ess_quadrants.json")).unwrap();
        let quadrants = [(4609_i64, [57714_i64, 57715_i64]), (4610, [57716, 57719]),
            (4611, [57720, 57721]), (4612, [57717, 57718])];
        let mut seen = std::collections::BTreeSet::new();
        for (list, expected) in quadrants {
            let regions = policy["quadrants"].as_array().unwrap().iter()
                .find(|q| q["location_list_id"].as_i64() == Some(list)).unwrap()["region_ids"].as_array().unwrap();
            let system = *f.f.sde.ess.systems().iter().find(|&&id| f.f.sde.map.system(id).unwrap().region_id
                .is_some_and(|region| regions.iter().any(|r| r.as_i64() == Some(region)))).unwrap();
            let keys = f.rpc("dynamicResourceCacheMgr", "GetESSReserveBankKeys", &[Value::Int(system)]).await;
            assert_eq!(keys, Value::list(expected.into_iter().map(Value::Int)));
            seen.extend(expected);
        }
        assert_eq!(seen.len(), 8);
        let non_ess = f.f.sde.map.systems().find(|s| f.f.sde.ess.systems().binary_search(&s.solar_system_id).is_err()).unwrap().solar_system_id;
        assert_eq!(f.rpc("dynamicResourceCacheMgr", "GetESSReserveBankKeys", &[Value::Int(non_ess)]).await, Value::list([]));
        f.f.client.session.apply(vec![("solarsystemid2", Value::Int(non_ess))]);
        assert_eq!(f.rpc("essMgr", "GetDataForClientSolarSystem", &[]).await, Value::None);
        assert_eq!(f.rpc("dynamicBountyMgr", "GetOutputForClientSolarSystem", &[]).await, Value::tuple([Value::None, Value::Bool(false)]));
        f.f.client.session.apply(vec![("solarsystemid2", Value::Int(f.system))]);
        let (other, _) = f.f.add_pilot().await;
        f.other = Some(other);
        let mut keys = Vec::new();
        for owner in [f.f.owner, other] {
            for &kind in &seen {
                keys.push(infinity_storage::dao::items::transfers::insert(&f.f.db, i32::try_from(kind).unwrap(), owner, owner,
                    infinity_core::consts::FLAG_HANGAR, 1).await.unwrap());
            }
        }
        let assets = crate::dao::tests::item_state(&f.f.db, &keys).await.unwrap();
        let wallets = [balance(&f.f.db, f.f.owner).await, balance(&f.f.db, other).await];
        let corp = corporate_balance(&f.f.db, f.corporation).await;
        let bank = super::super::wire::data(&f.row().await, &[]);
        let session: Vec<_> = f.f.client.session.attributes().map(|(k, v)| (k.to_owned(), v.clone())).collect();
        let count = f.f.client.outbox.len();
        let kwargs = Value::Dict(vec![]);
        for method in ["AttemptLinkToMainBank", "AttemptLinkToReserveBank", "RequestMainBankUnlink", "RequestReserveBankUnlink", "RequestUnlockReserveBank"] {
            let args = if method == "RequestUnlockReserveBank" { vec![Value::Int(f.f.sde.ess.reserve_keys(f.system)[0])] } else { vec![] };
            let call = Call { request: None, service: "essMgr", method, args: &args, kwargs: &kwargs, bound: false, bind_params: None };
            if method.starts_with("Request") && method.ends_with("Unlink") {
                assert_eq!(crate::services::dispatch(&mut f.f.client, &call).await.unwrap(), Value::None);
                continue;
            }
            let error = crate::services::dispatch(&mut f.f.client, &call).await.unwrap_err();
            let CallError::User { msg, dict } = error else { panic!("write must be an honest UserError") };
            assert_eq!(msg, infinity_core::messages::MSG_CUSTOM_NOTIFY);
            assert_eq!(dict, vec![("notify".into(), Value::unicode(infinity_core::messages::ess::LINK_REFUSED))]);
            let encoded = infinity_service::values::user_error(&msg, dict);
            capture("service_error", "essMgr", method, &args, Some(&encoded));
            roundtrip(&encoded);
        }
        // A normal malformed read is a boundary UserError, never an internal fault.
        for (args, bound) in [(vec![Value::unicode("not-a-system")], false), (vec![Value::Int(f.system)], true)] {
            let call = Call { request: None, service: "dynamicResourceCacheMgr", method: "GetESSReserveBankKeys", args: &args, kwargs: &kwargs, bound, bind_params: None };
            let error = crate::services::dispatch(&mut f.f.client, &call).await.unwrap_err();
            let CallError::User { msg, dict } = error else { panic!("invalid input must be UserError") };
            assert_eq!(msg, infinity_core::messages::MSG_CUSTOM_NOTIFY);
            assert_eq!(dict, vec![("notify".into(), Value::unicode(infinity_core::messages::ess::INVALID_REQUEST))]);
            let encoded = infinity_service::values::user_error(&msg, dict);
            capture("service_error", call.service, call.method, &args, Some(&encoded));
        }
        assert_eq!(crate::dao::tests::item_state(&f.f.db, &keys).await.unwrap(), assets);
        assert_eq!([balance(&f.f.db, f.f.owner).await, balance(&f.f.db, other).await], wallets);
        assert_eq!(corporate_balance(&f.f.db, f.corporation).await, corp);
        assert_eq!(super::super::wire::data(&f.row().await, &[]), bank);
        assert_eq!(f.f.client.session.attributes().map(|(k, v)| (k.to_owned(), v.clone())).collect::<Vec<_>>(), session);
        assert_eq!(f.f.client.outbox.len(), count);
        let histories: i64 = f.f.db.query_one("SELECT (SELECT count(*) FROM game.ess_bank_thefts WHERE solar_system_id=$1) + (SELECT count(*) FROM game.ess_autopay_history WHERE solar_system_id=$1) AS count", &[&f.system]).await.unwrap().get("count");
        assert_eq!(histories, 0);
    }).await;
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
