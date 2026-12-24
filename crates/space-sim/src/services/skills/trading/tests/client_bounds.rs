//! Synthetic boundary amounts exercise the real injector and allocation RPCs.
//! Optional captures retain helper-dispatch payloads, not root dispatch or TCP
//! delivery. The shared journal dispatches at the root, so it cannot capture this
//! helper without changing the exercised path. Native Trinity animation is not
//! covered; the existing Rust round-trips are not original-client evidence.
use super::*;
use crate::services::tests::{client, fixture};
use infinity_service::call::{Call, CallResult};
use infinity_storage::dao::characters::attributes;
use infinity_core::hash::{hex_bytes, sha256_hex};
use serde_json::{json, Value as Json};
use std::{io::{Read, Write}, path::PathBuf};
use sha2::Digest;

/// Synthetic historical balance, deliberately beyond Windows Python 2 int.
const HISTORICAL_FREE_POINTS: i64 = 9_000_000_000_123;

struct BoundsCapture { directory: PathBuf, scenario: &'static str, receipt: Json, sequence: usize }

fn put_capture(path: PathBuf, value: &Json) {
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    file.write_all(&serde_json::to_vec_pretty(value).unwrap()).unwrap();
    file.sync_all().unwrap();
}

fn integer(value: i64) -> Json {
    json!({"type":if i32::try_from(value).is_ok() { "int" } else { "long" },"value":value})
}

fn limit_oracle(type_id: i32, limit: i64) -> Json {
    json!({"type":"UserError","class":"eveexceptions.UserError",
        "message":messages::MSG_INJECTOR_SKILL_POINT_LIMIT_REACHED,
        "dict":{"type":"dict","entries":[
            [{"type":"str","value":"typeID"},integer(i64::from(type_id))],
            [{"type":"str","value":"limit"},integer(limit)]]}})
}

impl BoundsCapture {
    fn start(scenario: &'static str) -> Option<Self> {
        let directory = PathBuf::from(std::env::var_os("SKILL_BOUNDS_CAPTURE_DIR")?);
        let receipt_bytes = std::fs::read(std::env::var_os("SKILL_BOUNDS_SOURCE_RECEIPT").expect("source receipt required")).unwrap();
        let source: Json = serde_json::from_slice(&receipt_bytes).unwrap();
        let argv: Vec<_> = std::env::args().collect();
        assert_eq!(source["producer_argv"], json!(argv));
        assert!(argv.iter().any(|arg| arg == "--exact") && argv.iter().any(|arg| arg.ends_with(scenario)));
        for (key, size) in [("base_sha", 40), ("head_sha", 40), ("dirty_diff_sha256", 64)] {
            let value = source[key].as_str().unwrap();
            assert_eq!(value.len(), size);
            assert!(value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()));
        }
        let binary = std::env::current_exe().unwrap();
        assert_eq!(PathBuf::from(source["binary_path"].as_str().unwrap()).canonicalize().unwrap(), binary.canonicalize().unwrap());
        let mut file = std::fs::File::open(binary).unwrap();
        let mut digest = sha2::Sha256::new();
        let mut buffer = [0; 16384];
        loop {
            let size = file.read(&mut buffer).unwrap();
            if size == 0 { break; }
            digest.update(&buffer[..size]);
        }
        let receipt = json!({"source":source,"source_receipt_sha256":sha256_hex(&receipt_bytes),
            "binary_sha256":hex_bytes(&digest.finalize()),"argv":argv});
        Some(Self { directory, scenario, receipt, sequence: 0 })
    }

    async fn call(capture: &mut Option<Self>, c: &mut crate::client::Client, method: &str, args: &[Value], expected: Json) -> CallResult {
        let Some(capture) = capture else { return rpc(c, method, args).await; };
        capture.sequence += 1;
        let stem = format!("{}-{:02}", capture.scenario, capture.sequence);
        // Freeze independent caller facts before dispatch, never from the reply.
        let request = marshal::dumps(&Value::Tuple(args.to_vec()));
        let oracle = json!({"schema":"skill-bounds-expectations-v1","scenario":capture.scenario,
            "sequence":capture.sequence,"service":"skillHandler","method":method,
            "bound":true,"bind_params":null,"kwargs":{"type":"None"},
            "args_hex":hex_bytes(&request),"args_size":request.len(),"args_sha256":sha256_hex(&request),
            "synthetic":{"historical_free_points":integer(HISTORICAL_FREE_POINTS),"windows_int_max":integer(i64::from(i32::MAX))},
            "expected":expected});
        let oracle_bytes = serde_json::to_vec_pretty(&oracle).unwrap();
        put_capture(capture.directory.join(format!("{stem}.expectations.json")), &oracle);
        let result = rpc(c, method, args).await;
        let payload = match &result {
            Ok(value) => marshal::dumps(value),
            Err(CallError::User { msg, dict }) => marshal::dumps(&infinity_service::values::user_error(msg, dict.clone())),
            Err(CallError::Internal(error)) => panic!("capture RPC internal error: {error:?}"),
        };
        let output = json!({"schema":"skill-bounds-capture-v1","evidence":"skill-handler-helper-dispatch",
            "receipt":capture.receipt,"oracle":oracle,"expectations_sha256":sha256_hex(&oracle_bytes),
            "outcome":if result.is_ok() { "success" } else { "user_error" },
            "marshal_hex":hex_bytes(&payload),"marshal_size":payload.len(),"marshal_sha256":sha256_hex(&payload)});
        put_capture(capture.directory.join(format!("{stem}.capture.json")), &output);
        result
    }
}

pub(super) async fn rpc(c: &mut crate::client::Client, method: &str, args: &[Value]) -> CallResult {
    let kwargs = Value::None;
    let call = Call { request: None, service: "skillHandler", method, args, kwargs: &kwargs, bound: true, bind_params: None };
    crate::services::skills::skill_handler::dispatch(c, &call).await.expect("skillHandler consumer")
}

pub(super) fn assert_limit(result: CallResult, type_id: i32, limit: i64) {
    assert!(matches!(result, Err(CallError::User { msg, dict })
        if msg == messages::MSG_INJECTOR_SKILL_POINT_LIMIT_REACHED
            && dict == vec![("typeID".into(), Value::Int(i64::from(type_id))), ("limit".into(), Value::Int(limit))]));
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn injector_precheck_and_confirmation_preserve_assets_at_windows_balance_boundary() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let scenario = crate::tests::catch_scenario(async {
        let (mut c, _peer) = client(db.clone(), f.character).await;
        let mut capture = BoundsCapture::start("injector_precheck_and_confirmation_preserve_assets_at_windows_balance_boundary");
        let station = c.sde.map.stations().next().unwrap().station_id;
        db.execute("UPDATE game.characters SET station_id=$2 WHERE character_id=$1", &[&f.character, &station]).await.unwrap();
        let injector = transfers::insert(&db, FULL_INJECTOR, f.character, station, FLAG_HANGAR, 1).await.unwrap();
        let booster = c.sde.types.iter().find(|t| t.attribute(ATTR_NON_DIMINISHING_SKILL_INJECTOR_USES).is_some_and(|v| v >= 1.0 && v.fract() == 0.0)).expect("credit booster");
        let expiry = infinity_core::time::filetime_now() + infinity_core::consts::FILETIME_DAY;
        let credit: i64 = db.query_one("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,singleton,brain_expires_at,brain_effect_ids) VALUES ($1,$2,$2,$3,true,$4,ARRAY[]::integer[]) RETURNING item_id", &[&booster.type_id, &f.character, &infinity_core::consts::FLAG_BOOSTER, &expiry]).await.unwrap().get("item_id");
        db.execute("INSERT INTO game.item_attributes (item_id,attribute_id,value) VALUES ($1,$2,1)", &[&credit, &ATTR_NON_DIMINISHING_SKILL_INJECTOR_USES]).await.unwrap();
        let limit = i64::from(i32::MAX);
        let amount = injector_yield(&c.sde, FULL_INJECTOR, 1, limit, 1, true).unwrap().0;
        for balance in [limit - amount + 1, limit + 1] {
            db.execute("UPDATE game.characters SET free_skill_points=$2 WHERE character_id=$1", &[&f.character, &balance]).await.unwrap();
            let before = fixture::skill_fingerprint(&db, f.character).await.unwrap();
            for method in ["CheckInjectionConstraints", "InjectSkillpoints"] {
                assert_limit(BoundsCapture::call(&mut capture, &mut c, method, &[Value::Int(injector), Value::Int(1)], limit_oracle(FULL_INJECTOR, limit)).await, FULL_INJECTOR, limit);
                assert_eq!(fixture::skill_fingerprint(&db, f.character).await.unwrap(), before);
                assert_eq!(available_credits(&db, &c.sde, f.character, infinity_core::time::filetime_now()).await.unwrap(), 1);
            }
        }
        // A mini injector's own lower trained-plus-free limit takes precedence.
        let mini = transfers::insert(&db, MINI_INJECTOR, f.character, station, FLAG_HANGAR, 1).await.unwrap();
        let mini_limit = c.sde.types.attribute(MINI_INJECTOR, MAX_CHARACTER_POINTS).unwrap() as i64;
        for method in ["CheckInjectionConstraints", "InjectSkillpoints"] {
            assert_limit(BoundsCapture::call(&mut capture, &mut c, method, &[Value::Int(mini), Value::Int(1)], limit_oracle(MINI_INJECTOR, mini_limit)).await, MINI_INJECTOR, mini_limit);
        }
        db.execute("UPDATE game.characters SET free_skill_points=$2 WHERE character_id=$1", &[&f.character, &(limit - amount)]).await.unwrap();
        let before = fixture::skill_fingerprint(&db, f.character).await.unwrap();
        BoundsCapture::call(&mut capture, &mut c, "CheckInjectionConstraints", &[Value::Int(injector), Value::Int(1)], json!({"type":"None"})).await.unwrap();
        assert_eq!(fixture::skill_fingerprint(&db, f.character).await.unwrap(), before);
        BoundsCapture::call(&mut capture, &mut c, "InjectSkillpoints", &[Value::Int(injector), Value::Int(1)], json!({"type":"None"})).await.unwrap();
        assert_eq!(attributes::free_points(&db, f.character).await.unwrap(), limit);
        assert!(infinity_storage::dao::items::inventory::type_id(&db, injector).await.unwrap().is_none());
        assert_eq!(available_credits(&db, &c.sde, f.character, infinity_core::time::filetime_now()).await.unwrap(), 0);
    }).await;
    fixture::cleanup(&db, f).await.unwrap();
    if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires INFINITY_TEST_DATABASE_URL pointing to an initialized dedicated test database with SDE"]
async fn historical_large_free_points_remain_exact_through_reads_previews_and_allocation() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let f = fixture::create(&db).await.unwrap();
    let scenario = crate::tests::catch_scenario(async {
        let (mut c, _peer) = client(db.clone(), f.character).await;
        let mut capture = BoundsCapture::start("historical_large_free_points_remain_exact_through_reads_previews_and_allocation");
        let skill = c.sde.types.iter().find(|t| t.category_id == Some(infinity_core::consts::CATEGORY_SKILL)
            && t.published == Some(true) && requirements::requirements(&c.sde, t.type_id).next().is_none()).unwrap().type_id;
        let rank = training::skill_type(&c.sde, skill).rank;
        let first = formulas::sp_for_level(rank, 1);
        let second = formulas::sp_for_level(rank, 2);
        let balance = HISTORICAL_FREE_POINTS;
        db.execute("UPDATE game.characters SET free_skill_points=$2 WHERE character_id=$1", &[&f.character, &balance]).await.unwrap();
        infinity_storage::dao::skills::training::starting_skill(&db, f.character, skill, 0, 0).await.unwrap();
        db.execute("INSERT INTO game.skill_queue (character_id,position,type_id,to_level,start_sp,dest_sp,start_time,end_time) VALUES ($1,0,$2,2,0,$3,NULL,NULL)", &[&f.character, &skill, &second]).await.unwrap();
        let full = BoundsCapture::call(&mut capture, &mut c, "GetFreeSkillPoints", &[], integer(balance)).await.unwrap();
        assert_eq!(marshal::loads(&marshal::dumps(&full)).unwrap(), Value::Int(balance));
        let targets = Value::list([Value::tuple([Value::Int(i64::from(skill)), Value::Int(2)])]);
        let expected = Value::Dict(vec![(Value::Int(i64::from(skill)), Value::Int(second))]);
        for (method, args) in [("GetFreeSkillPointsAppliedToQueue", vec![]), ("GetFreeSkillPointsAppliedToSkills", vec![targets.clone()])] {
            let value = BoundsCapture::call(&mut capture, &mut c, method, &args, json!({"type":"dict","entries":[[integer(i64::from(skill)),integer(second)]]})).await.unwrap();
            assert_eq!(marshal::loads(&marshal::dumps(&value)).unwrap(), expected);
        }
        BoundsCapture::call(&mut capture, &mut c, "ApplyFreeSkillPoints", &[Value::Int(i64::from(skill)), Value::Int(first)], integer(balance - first)).await.unwrap();
        assert_eq!(attributes::free_points(&db, f.character).await.unwrap(), balance - first);
        BoundsCapture::call(&mut capture, &mut c, "ApplyFreeSkillPointsToQueue", &[], json!({"type":"None"})).await.unwrap();
        let queue_and_free = BoundsCapture::call(&mut capture, &mut c, "GetSkillQueueAndFreePoints", &[], json!({"type":"tuple","length":2,"indices":{"1":integer(balance - second)}})).await.unwrap();
        assert_eq!(marshal::loads(&marshal::dumps(&queue_and_free)).unwrap().items().unwrap()[1], Value::Int(balance - second));
        assert_eq!(attributes::free_points(&db, f.character).await.unwrap(), balance - second);
        let third = formulas::sp_for_level(rank, 3);
        let targets = Value::list([Value::tuple([Value::Int(i64::from(skill)), Value::Int(3)])]);
        BoundsCapture::call(&mut capture, &mut c, "ApplyFreeSkillPointsToSkills", &[targets], json!({"type":"None"})).await.unwrap();
        assert_eq!(attributes::free_points(&db, f.character).await.unwrap(), balance - third);
        assert_eq!(BoundsCapture::call(&mut capture, &mut c, "GetFreeSkillPoints", &[], integer(balance - third)).await.unwrap(), Value::Int(balance - third));
        let trained = infinity_storage::dao::skills::training::current(&db, f.character).await.unwrap();
        assert_eq!(trained.iter().find(|row| row.type_id == skill).unwrap().skill_points, third);
    }).await;
    fixture::cleanup(&db, f).await.unwrap();
    if let Err(panic) = scenario { std::panic::resume_unwind(panic); }
}
