//! Two independent LaunchFromShip callers in one real ballpark. Exercises
//! playerOwned.py and moonmining.py against game.items, starbases and jobs.
//! The dedicated database has no scheduler runner; only fixture deadlines
//! are moved back in time. No UI or attached POS modules are simulated.
use super::*;
use crate::{db::Db, services::{self, tests::fixture}};
use infinity_core::consts::{GROUP_MOON, GROUP_SOLAR_SYSTEM};
use marshal::Value::{Int, Bool};
use serde_json::json;

mod billing;
mod scene;

struct Pilot {
    client: Client,
    _peer: tokio::net::TcpStream,
    owner: fixture::Fixture,
    ship: i64,
    corp: i64,
    system: i64,
}

// Print the actual marshal stream, not Debug output or reconstructed rows.
// A native consumer can read these records from the exact test's stdout.
pub(super) fn capture(method: &str, value: &Value) {
    let bytes = marshal::dumps(value);
    marshal::loads(&bytes).unwrap();
    println!("POS_NATIVE {}", json!({"method":method,"marshal":bytes}));
}

fn refusal(result: CallResult) {
    assert!(matches!(&result, Err(CallError::User { .. })), "expected game refusal: {result:?}");
}

impl Pilot {
    async fn rpc(&mut self, service: &str, method: &str, args: &[Value], container: Option<i64>, kwargs: Value) -> CallResult {
        let params = match service {
            "ship" => Some(Value::tuple([Int(self.system), Int(GROUP_SOLAR_SYSTEM)])),
            "invInventory" => Some(Value::tuple([Int(container.unwrap())])),
            _ if method == "GetControlTowers" => None,
            _ => Some(Int(self.system)),
        };
        let call = Call { request: None, service, method, args, kwargs: &kwargs,
            bound: params.is_some(), bind_params: params.as_ref() };
        Box::pin(services::dispatch(&mut self.client, &call)).await
    }

    async fn pos(&mut self, method: &str, args: &[Value]) -> CallResult {
        let value = self.rpc("posMgr", method, args, None, Value::None).await?;
        if method.starts_with("Get") { capture(method, &value); }
        Ok(value)
    }

    async fn cargo(&self, ty: i32, count: i64) -> i64 {
        dao::items::transfers::insert(&self.client.db, ty, self.owner.character, self.ship, FLAG_CARGO, count).await.unwrap()
    }

    async fn launch(&mut self, source: i64) -> Option<i64> {
        let args = [Value::list([Value::tuple([Int(source), Int(1)])]), Int(self.corp), Int(0)];
        let Value::Dict(rows) = self.rpc("ship", "Drop", &args, None, Value::None).await.unwrap() else { panic!("missing launch report") };
        let [(Int(id), Value::List(results))] = rows.as_slice() else { panic!("bad launch report: {rows:?}") };
        assert_eq!(*id, source);
        match results.as_slice() {
            [Int(item)] => Some(*item),
            [Value::Tuple(error)] if error.len() == 2 && error[0].as_text().is_some() => None,
            _ => panic!("bad launch result: {results:?}"),
        }
    }

    async fn catalogue(&mut self) {
        let types: Vec<_> = self.client.sde.types.iter().map(|ty| ty.type_id)
            .filter(|&ty| self.client.sde.starbases.get(ty).is_some()).collect();
        assert_eq!(types.len(), 44);
        for ty in [4361, 16286] { assert!(types.contains(&ty)); }
        for ty in types {
            let source = self.cargo(ty, 1).await;
            let launched = self.launch(source).await;
            if matches!(ty, 4361 | 16286) {
                assert_eq!(launched, None);
                self.check_cargo(source, ty).await;
            } else {
                assert_eq!(launched, Some(source), "tower type {ty}");
                self.retrieve(source, ty).await;
            }
        }
    }

    async fn check_cargo(&self, id: i64, ty: i32) {
        assert!(store::get(&self.client.db, id, false).await.unwrap().is_none());
        let item = one(&self.client.db, &self.client.sde, id).await.unwrap();
        assert_eq!((item.owner_id,item.location_id,item.flag_id,item.type_id,item.quantity),
            (self.owner.character,self.ship,FLAG_CARGO,ty,1));
    }

    async fn retrieve(&mut self, id: i64, ty: i32) {
        self.rpc("ship", "Scoop", &[Int(id)], None, Value::None).await.unwrap();
        self.check_cargo(id, ty).await;
        assert_eq!(self.client.world.with(self.system, move |s| s.ball(id).is_none()).await, Some(true));
    }

    async fn split(&mut self, ty: i32) -> i64 {
        let source = self.cargo(ty, 2).await;
        let id = self.launch(source).await.unwrap();
        assert_ne!(id, source);
        self.check_cargo(source, ty).await;
        let row = self.row(id, "free").await;
        assert_eq!((row.corp_id,row.moon_id,row.due_ms), (self.corp,None,None));
        let item = one(&self.client.db, &self.client.sde, id).await.unwrap();
        assert_eq!((item.owner_id,item.location_id,item.quantity,item.singleton),(self.corp,self.system,1,true));
        id
    }

    async fn row(&self, id: i64, phase: &str) -> Tower {
        let row = store::get(&self.client.db, id, false).await.unwrap().unwrap();
        assert_eq!(row.phase, phase);
        row
    }

    async fn anchor(&mut self, id: i64) -> CallResult {
        self.pos("AnchorStructure", &[Int(id), Value::tuple([Int(0),Int(0),Int(0)])]).await
    }

    async fn manage(&mut self, id: i64, moon: i64) {
        use infinity_service::values::value_field;
        assert_eq!(self.pos("GetMoonForTower", &[Int(id)]).await.unwrap(), Value::tuple([Int(moon),Value::None]));
        let permissions = self.pos("GetStarbasePermissions", &[Int(id)]).await.unwrap();
        let [flags, usage] = permissions.items().unwrap() else { panic!("expected deployment and usage") };
        assert_eq!(flags.get("anchor"), Some(&Int(0)));
        let updated = Value::Dict(["anchor","unanchor","online","offline"].into_iter().map(|key| (Value::str(key), Int(1))).collect());
        self.pos("SetStarbasePermissions", &[Int(id),updated.clone(),usage.clone()]).await.unwrap();
        let current = self.pos("GetStarbasePermissions", &[Int(id)]).await.unwrap();
        assert_eq!(current.items().unwrap()[0], updated);
        let sentry = self.pos("GetTowerSentrySettings", &[Int(id)]).await.unwrap();
        assert_eq!(value_field(&sentry,"line").unwrap().items().unwrap(), &[Value::None,Value::None,Bool(false),Bool(false),Int(self.corp)]);
        refusal(self.pos("SetTowerSentrySettings", &[Int(id),Value::None,Value::None,Bool(false),Bool(false),Bool(true)]).await);
        self.pos("SetTowerSentrySettings", &[Int(id),Value::Float(-2.5),Value::None,Bool(false),Bool(true),Bool(false)]).await.unwrap();
        let sentry = self.pos("GetTowerSentrySettings", &[Int(id)]).await.unwrap();
        assert_eq!(value_field(&sentry,"line").unwrap().items().unwrap()[0],Value::Float(-2.5));
        for enabled in [false,true] {
            self.pos("SetTowerNotifications", &[Int(id),Bool(true),Bool(enabled)]).await.unwrap();
            let settings = self.pos("GetTowerNotificationSettings", &[Int(id)]).await.unwrap();
            assert_eq!(value_field(&settings,"showInCalendar"), Some(&Bool(true)));
            assert_eq!(value_field(&settings,"sendFuelNotifications"), Some(&Bool(enabled)));
        }
        let mut last = None;
        for _ in 0..2 {
            self.pos("SetTowerPassword", &[Int(id),Value::unicode("False")]).await.unwrap();
            let row = self.row(id,"anchored").await;
            assert!(!row.settings.contains("False"));
            let data: serde_json::Value = serde_json::from_str(&row.settings).unwrap();
            let code = data["harmonic"].as_i64().unwrap();
            assert!(code > 0);
            let verifier = &data["verifier"];
            assert_eq!(verifier["version"],1);
            let salt: [u8;16] = serde_json::from_value(verifier["salt"].clone()).unwrap();
            let digest: [u8;32] = serde_json::from_value(verifier["digest"].clone()).unwrap();
            assert!(digest == pbkdf2::pbkdf2_hmac_array::<sha2::Sha256,32>(b"False",&salt,600_000));
            if let Some((old, previous)) = last { assert!(old != code && previous != salt); }
            last = Some((code,salt));
        }
        self.pos("SetTowerPassword", &[Int(id),Bool(false),Bool(true),Bool(false)]).await.unwrap();
        let view = snapshot(&self.row(id,"anchored").await).unwrap();
        assert_eq!((view.field_id,view.harmonic,view.allow_corp,view.allow_alliance),(None,-1,true,false));
        let ball = self.client.world.ball(self.system,id).await.unwrap();
        assert_eq!((ball.owner_id,ball.corp_id,ball.free),(self.corp,self.corp,false));
        assert!(ball.slim.contains(&("harmonic",Int(view.harmonic))));
        capture("TowerSlim",&Value::Dict(ball.slim.iter().map(|(key,value)|(Value::str(*key),value.clone())).collect()));
    }
}

async fn race(a: &mut Pilot, b: &mut Pilot, moon: i64, ty: i32) {
    let (x,y) = tokio::join!(a.split(ty), b.split(ty));
    let (winner,loser,id,other) = match tokio::join!(a.anchor(x), b.anchor(y)) {
        (Ok(Value::None), Err(CallError::User { .. })) => (a,b,x,y),
        (Err(CallError::User { .. }), Ok(Value::None)) => (b,a,y,x),
        pair => panic!("expected exactly one moon winner: {pair:?}"),
    };
    assert_eq!(winner.row(id,"anchoring").await.moon_id,Some(moon));
    assert_eq!(loser.row(other,"free").await.moon_id,None);
    assert_eq!(loser.pos("GetControlTowers", &[]).await.unwrap(),Value::list([]));
    assert_eq!(winner.pos("GetControlTowers", &[]).await.unwrap(),
        Value::list([Value::tuple([Int(ty.into()),Int(id),Int(winner.system)])]));
    refusal(loser.pos("GetMoonForTower", &[Int(id)]).await);
    refusal(winner.anchor(id).await);
    // The live Lua orbital adapters must still issue the skyhook-specific
    // refusal for a tower ID, not consume either call as a POS operation.
    for method in ["AnchorOrbital","UnanchorOrbital"] {
        let result = winner.pos(method,&[Int(id)]).await;
        assert!(matches!(result,Err(CallError::User {ref dict,..}) if dict.iter().any(|(key,value)|
            key=="notify" && value==&Value::unicode(infinity_core::messages::INSUFFICIENT_ROLE_FOR_OPERATION))),
            "{method}: {result:?}");
    }
    winner.deadline(id,"anchoring",0,false).await;
    // The cached session still claims Config; only the live role should count.
    let db = winner.client.db.clone();
    fixture::assign_corporation(&db,winner.owner.character,winner.corp,FUEL & !CONFIG).await.unwrap();
    refusal(winner.pos("GetControlTowers",&[]).await);
    assert_eq!(winner.pos("GetMoonForTower",&[Int(id)]).await.unwrap(),Value::tuple([Int(moon),Value::None]));
    refusal(winner.pos("SetTowerNotifications",&[Int(id),Bool(true),Bool(false)]).await);
    fixture::assign_corporation(&db,winner.owner.character,winner.corp,CONFIG).await.unwrap();
    winner.manage(id,moon).await;
    winner.billing(id,moon,ty).await;
    // Prove the loser had a valid placement and can take the released slot.
    loser.anchor(other).await.unwrap();
    assert_eq!(loser.row(other,"anchoring").await.moon_id,Some(moon));
    loser.deadline(other,"anchoring",0,false).await;
    loser.release(other,ty).await;
}

#[tokio::test(flavor="multi_thread", worker_threads=2)]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL, full SDE and Lua content"]
async fn competing_towers_management_fuel_and_recovery() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    let world = World::new(db.clone(),sde.clone(),1);
    let mut config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
    config.lua.enabled = true;
    config.lua.call_budget_ms = config.lua.call_budget_ms.max(10_000);
    let cfg = Arc::new(config);
    fixture::start_content_host(&cfg,&db,&sde,&world).await;
    let (system,moon,ty,position) = scene::site(&db,&sde).await;
    let mut a = Pilot::new(&world,&cfg,system,position).await;
    let mut b = Pilot::new(&world,&cfg,system,space::add(position,[0.0,30_000.0,0.0])).await;
    let result = crate::tests::catch_scenario(Box::pin(async {
        a.catalogue().await;
        race(&mut a,&mut b,moon,ty).await;
    })).await;
    a.cleanup().await;
    b.cleanup().await;
    if let Err(error) = result { std::panic::resume_unwind(error); }
}
