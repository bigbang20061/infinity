//! Optional passive receipts for card activation and wormhole polarization tests.
//! Mirrors userSvc and wormholeMgr argument/results, using fixture-authored oracles.
//! Uses the production UserError serializer; captures exclude MachoNet/TCP envelopes,
//! notifications and GUI delivery. Existing test dispatch and assertions stay in place.
use crate::client::Client;
use infinity_service::call::{Call, CallError, CallResult};
use marshal::Value;
use serde_json::{json, Value as Json};
use std::{io::Read, path::PathBuf, sync::{OnceLock, atomic::{AtomicUsize, Ordering}}};
use infinity_core::hash::{hex_bytes, sha256_hex};
use sha2::{Digest, Sha256};

fn typed(value: &Value) -> Json {
    match value {
        Value::None => json!({"type":"None"}),
        Value::Int(value) => json!({"type":if i32::try_from(*value).is_ok() {"int"} else {"long"},"value":value}),
        Value::Bytes(value) => json!({"type":"str","value":std::str::from_utf8(value).unwrap()}),
        Value::Unicode(value) => json!({"type":"unicode","value":value}),
        Value::Tuple(values) => json!({"type":"tuple","items":values.iter().map(typed).collect::<Vec<_>>()}),
        Value::Dict(values) => json!({"type":"dict","entries":values.iter().map(|(k,v)|json!([typed(k),typed(v)])).collect::<Vec<_>>()}),
        other => panic!("unsupported capture oracle: {other:?}"),
    }
}
fn outcome(result: &CallResult) -> (Value, Json) {
    match result {
        Ok(value) => (value.clone(), json!({"type":"success","value":typed(value)})),
        Err(CallError::User {msg,dict}) => (
            infinity_service::values::user_error(msg,dict.clone()),
            json!({"type":"UserError","message":msg,"dict":typed(&Value::dict(dict.clone()))})),
        Err(CallError::Internal(error)) => panic!("unexpected internal error in real capture: {error:#}"),
    }
}
fn frame(value: &Value) -> Json {
    let bytes = marshal::dumps(value);
    json!({"hex":hex_bytes(&bytes),"size":bytes.len(),"sha256":sha256_hex(&bytes)})
}
fn save(path: &std::path::Path, value: &Json) {
    let file = std::fs::OpenOptions::new().write(true).create_new(true).open(path).unwrap();
    serde_json::to_writer_pretty(&file,value).unwrap();
    file.sync_all().unwrap();
}
pub(super) struct Pending {
    path: PathBuf,
    oracle: Json,
    oracle_hash: String,
    request: Json,
    receipt: Json,
}
impl Pending {
    pub(super) fn begin(client: &Client, call: &Call<'_>, expected: CallResult, boundary: &str) -> Option<Self> {
        let directory = PathBuf::from(std::env::var_os("CARD_WORMHOLE_CAPTURE_DIR")?);
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let sequence = SEQUENCE.fetch_add(1,Ordering::Relaxed) + 1;
        let thread = std::thread::current();
        let exact = thread.name().expect("named exact test");
        let run_id = std::env::var("CARD_WORMHOLE_RUN_ID").expect("actual run id required");
        let source: Json = serde_json::from_str(&std::env::var("CARD_WORMHOLE_SOURCE_BINDING").expect("actual source binding required")).unwrap();
        let argv: Vec<_> = std::env::args().collect();
        assert_eq!(source["producer_argv"],json!(argv));
        assert_eq!(source["binary_path"],json!(std::env::current_exe().unwrap().to_string_lossy()));
        assert!(source["dirty"].is_boolean(),"source dirty flag required");
        for key in ["base_sha","head_sha","dirty_diff_sha256","producer_command","wip_summary"] {
            assert!(!source[key].as_str().expect("source field required").is_empty());
        }
        static BINARY_SHA256: OnceLock<String> = OnceLock::new();
        let binary_sha256 = BINARY_SHA256.get_or_init(|| {
            let mut executable = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
            let mut digest = Sha256::new();
            let mut buffer = [0;16384];
            loop { let count=executable.read(&mut buffer).unwrap(); if count==0 {break;} digest.update(&buffer[..count]); }
            hex_bytes(&digest.finalize())
        });
        let request = frame(&Value::tuple([Value::Tuple(call.args.to_vec()),call.kwargs.clone()]));
        let oracle = json!({"schema":"card-wormhole-oracle-v1","exact":exact,"sequence":sequence,"run_id":run_id,
            "service":call.service,"method":call.method,"args":typed(&Value::Tuple(call.args.to_vec())),
            "kwargs":typed(call.kwargs),"expected":outcome(&expected).1,"boundary":boundary,
            "session":{"charid":client.session.int("charid"),"shipid":client.session.int("shipid"),"stationid":client.session.int("stationid"),"solarsystemid":client.session.int("solarsystemid")}});
        let bytes = serde_json::to_vec_pretty(&oracle).unwrap();
        let oracle_hash = sha256_hex(&bytes);
        let path = directory.join(format!("{exact}-{sequence:02}"));
        save(&path.with_extension("expectations.json"),&oracle);
        Some(Self {path,oracle,oracle_hash,request,
            receipt:json!({"source":source,"binary_sha256":binary_sha256,"argv":argv,"run_id":run_id})})
    }
    pub(super) fn finish(self, result: &CallResult) {
        let (wire, actual) = outcome(result);
        save(&self.path.with_extension("capture.json"),&json!({"schema":"card-wormhole-capture-v1",
            "oracle":self.oracle,"expectations_sha256":self.oracle_hash,"receipt":self.receipt,
            "request":self.request,"reply":frame(&wire),"outcome":actual,
            "envelope":"production-value-or-UserError-not-MachoNet-exception-packet"}));
        assert_eq!(actual,self.oracle["expected"],"authored RPC capture oracle");
    }
}
