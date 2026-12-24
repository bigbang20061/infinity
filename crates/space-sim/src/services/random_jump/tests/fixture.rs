//! Shared arrangement and socket observations for the three filament scenarios.
//! Uses shared ship creation, connected owners and queued deep-space placement.
//! SQL below observes fixture-owned assets only; no rows are damaged to force errors.
use super::*;
use crate::services::{effects::tests::fixture as effects, tests::fixture::connected_owner};
use tokio::sync::oneshot;

pub(super) type Run = (oneshot::Sender<()>, oneshot::Receiver<()>, tokio::task::JoinHandle<anyhow::Result<()>>);
pub(super) struct Flow {
    pub db: crate::db::Db,
    pub sde: Arc<infinity_sde::Sde>,
    pub world: Arc<World>,
    pub ships: Vec<shared::ShipFixture>,
    pub peers: Vec<Conn>,
    runs: Vec<Run>,
    next: i64,
    pub source: i64,
}

pub(super) async fn resident() -> (crate::db::Db, Arc<infinity_sde::Sde>) {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = crate::tests::shared_sde(&db).await;
    (db, sde)
}

pub(super) fn source(sde: &infinity_sde::Sde, ty: i32) -> i64 {
    let attrs = attributes::Attributes::read(sde.types.get(ty).unwrap()).unwrap();
    sde.map.systems().find_map(|system| destination::candidates(sde, system.solar_system_id, 0, &attrs)
        .ok().map(|_| system.solar_system_id)).expect("resident source with a legal destination")
}

pub(super) async fn new(db: crate::db::Db, sde: Arc<infinity_sde::Sde>, source: i64, types: &[i32], count: usize, fleet: bool) -> Flow {
    let world = World::new(db.clone(), sde.clone(), 0);
    // A cold filament destination may need the published ESS policy.
    static CONTENT: tokio::sync::OnceCell<()> = tokio::sync::OnceCell::const_new();
    CONTENT.get_or_init(|| async {
        if !crate::lua::enabled() {
            let mut config = infinity_config::Config::load(std::mem::size_of::<crate::dao::mining_ledger::progress::ProgressLog>()).unwrap();
            config.lua.enabled = true;
            config.lua.scripts_dir = format!("{}/lua", env!("CARGO_MANIFEST_DIR"));
            shared::start_content_host(&config, &db, &sde, &world).await;
        }
        crate::services::ess::content::prepare().expect("filament destination ESS policy");
        crate::services::ess::initialize::run(&db, &sde).await.unwrap();
    }).await;
    let hull = sde.types.iter().find(|ty| ty.published == Some(true) && ty.category_id == Some(CATEGORY_SHIP)
        && ty.group_id != Some(GROUP_CAPSULE) && !sde.typelists.contains(infinity_sde::typelists::INVALID_SHIP_GROUPS_FOR_RANDOM_JUMP,
            ty.type_id, ty.group_id, ty.category_id) && ty.capacity.is_some_and(|v| v > 100.0))
        .expect("published legal cargo hull").type_id;
    let mut ships = Vec::new();
    let mut owners = Vec::new();
    let x = shared::space_arena_x(&sde, source);
    for index in 0..count {
        let specs: Vec<_> = if index == 0 { types.iter().map(|&type_id| shared::ShipItemSpec {
            type_id, flag_id: FLAG_CARGO, quantity: 2, singleton: false, online: false, attributes: &[],
        }).collect() } else { Vec::new() };
        let ship = shared::create_ship(&db, hull, shared::ShipLocation::Space { system: source }, &specs).await.unwrap();
        effects::admit(&db, &world, source, effects::ball(ship.ship, hull, ship.character, Some(ship.character), x + index as f64 * 100.0)).await;
        assert!(crate::services::ship::transition_fixture::place_stopped(&world, source, ship.ship, [x + index as f64 * 100.0, 0.0, 0.0]).await);
        owners.push(connected_owner::connect(&db, &sde, &world, &ship, source).await);
        ships.push(ship);
    }
    // Registration arms the real SESSIONCHANGEDELAY; wait for readiness, never bypass it.
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        while owners.iter().zip(&ships).any(|((client, _), ship)|
            !world.ship_change_ready(ship.character, client.session.sid, infinity_core::time::filetime_now())) {
            assert!(world.after(source, 100).await);
        }
    }).await.expect("registered filament cohort becomes ready before its first player action");
    // Fleet setup dispatches real service calls and checks their results.
    // Both travel phases enter through the original Client::run socket.
    let mut next = 1;
    if fleet {
        setup_call(&mut owners[0], ships[0].account, "fleetObjectHandler", "CreateFleet", vec![], None, &mut next).await;
        let fleet = owners[0].0.bound.values().find_map(|(service, value)| (service == "fleetObjectHandler").then(|| value.as_int()).flatten()).unwrap();
        setup_call(&mut owners[0], ships[0].account, "fleetObjectHandler", "Init", vec![Value::Int(i64::from(hull)), Value::None, Value::None], Some(fleet), &mut next).await;
        for index in 1..count {
            setup_call(&mut owners[0], ships[0].account, "fleetObjectHandler", "Invite", vec![Value::Int(ships[index].character), Value::None, Value::None, Value::None], Some(fleet), &mut next).await;
            setup_call(&mut owners[index], ships[index].account, "fleetObjectHandler", "AcceptInvite", vec![Value::Int(i64::from(hull))], Some(fleet), &mut next).await;
        }
    }
    let mut peers = Vec::new();
    let mut runs = Vec::new();
    for (client, peer) in owners { peers.push(peer); runs.push(connected_owner::start(client).await); }
    let mut flow = Flow { db, sde, world, ships, peers, runs, next, source };
    for index in 0..count { flow.rpc(index, "charUnboundMgr", "GetCohortsForUser", vec![], None).await.success(); }
    flow
}

async fn setup_call(owner: &mut (Client, Conn), _account: i64, service: &str, method: &str, args: Vec<Value>, bind: Option<i64>, next: &mut i64) {
    let binding = bind.map(Value::Int);
    let kwargs = Value::Dict(vec![]);
    let call = infinity_service::call::Call { request: None, service, method, args: &args,
        kwargs: &kwargs, bound: binding.is_some(), bind_params: binding.as_ref() };
    *next += 1;
    crate::services::dispatch(&mut owner.0, &call).await.expect("fleet setup refused");
}

fn request(account: i64, service: &str, method: &str, args: Vec<Value>, bind: Option<i64>, id: i64) -> Packet {
    let address = Address::Client { client_id: account, call_id: Value::Int(id), service: None };
    if let Some(bind) = bind {
        let inner = Value::tuple([Value::str(method), Value::Tuple(args), Value::Dict(vec![])]);
        call_req(address, account, service, "MachoBindObject", vec![Value::Int(bind), inner])
    } else { call_req(address, account, service, method, args) }
}

pub(super) struct Reply { pub request: Packet, pub packet: Packet, pub events: Vec<String> }
impl Reply {
    pub fn success(&self) -> Value {
        assert_eq!(self.packet.command, cmd::CALL_RSP, "RPC refused: {:?}", self.packet);
        marshal::loads(self.packet.body[0].as_bytes().unwrap()).unwrap()
    }
    pub fn refusal(&self, msg: &str, dict: Vec<(String, Value)>) {
        let expected = infinity_service::values::user_error(msg, dict);
        let expected = self.request.error_response(infinity_wire::macho::ERR_WRAPPEDEXCEPTION,
            Value::tuple([Value::str(marshal::dumps(&expected))]));
        assert_eq!(self.packet.to_value(), expected.to_value(), "wrong real RPC exception");
    }
}
fn observe_event(packet: &Packet, events: &mut Vec<String>) {
    let name = if packet.command == cmd::SESSIONCHANGENOTIFICATION { Some("SessionChange".into()) }
        else if let Address::Broadcast { broadcast_id, .. } = &packet.destination { broadcast_id.as_text().map(|name| name.into_owned()) }
        else { None };
    if let Some(name) = name {
        println!("FILAMENT_EVENT_CAPTURE {}", serde_json::json!({
            "encoding": "received-macho-packet-reencoded-marshal-stream",
            "event": name, "packet_marshal": marshal::dumps(&packet.to_value()),
        }));
        events.push(name);
    }
}
impl Flow {
    pub async fn rpc(&mut self, index: usize, service: &str, method: &str, args: Vec<Value>, bind: Option<i64>) -> Reply {
        let request = request(self.ships[index].account, service, method, args, bind, self.next);
        self.next += 1;
        self.peers[index].send(&request.to_value()).await.unwrap();
        let mut events = Vec::new();
        let packet = response_observing(&mut self.peers[index], &request.source, |packet| {
            observe_event(packet, &mut events);
        }).await;
        if matches!(method, "ActivateRandomJumpFilament" | "CallComponentFromClient") {
            println!("FILAMENT_RPC_CAPTURE {}", serde_json::json!({
                "encoding": "received-macho-packet-reencoded-marshal-stream",
                "service": service,
                "method": method,
                "account": self.ships[index].account,
                "call_id": self.next - 1,
                "request_marshal": marshal::dumps(&request.to_value()),
                "response_marshal": marshal::dumps(&packet.to_value()),
                "events": events,
            }));
        }
        Reply { request, packet, events }
    }
    pub async fn expect_event(&mut self, index: usize, name: &str, captured: &[String]) {
        if captured.iter().any(|event| event == name) { return; }
        tokio::time::timeout(std::time::Duration::from_secs(30), async {
            let mut events = Vec::new();
            loop {
                let value = self.peers[index].recv().await.unwrap().expect("original owner socket closed before notification");
                let packet = Packet::from_value(&value).unwrap();
                observe_event(&packet, &mut events);
                if events.iter().any(|event| event == name) { break; }
            }
        }).await.unwrap_or_else(|_| panic!("original owner {index} did not receive {name}"));
    }
    pub async fn consent(&mut self, index: usize, yes: bool) {
        assert_eq!(self.rpc(index, "charMgr", "SaveCharacterSetting", vec![Value::str("agreeFleetRandomJumpEnabled"), Value::str(if yes { "1" } else { "0" })], None).await.success(), Value::None);
    }
    pub async fn deploy(&mut self, item: usize) -> Reply {
        self.rpc(0, "randomJumpMgr", "ActivateRandomJumpFilament", vec![Value::Int(self.ships[0].items[item])], None).await
    }
    pub async fn click(&mut self, index: usize, trace: i64) -> Reply {
        self.rpc(index, "beyonce", "CallComponentFromClient", vec![Value::Int(trace), Value::str("filamentSpoolup"), Value::str("JumpThroughRandomFilamentGate")], Some(self.source)).await
    }
    pub async fn trace(&self) -> crate::space::Ball {
        let owner = self.ships[0].character;
        self.world.with(self.source, move |s| s.balls().find(|ball| ball.owner_id == owner && TRACE_TYPES.contains(&ball.type_id)).cloned())
            .await.flatten().expect("committed deployment trace")
    }
    pub async fn quantity(&self, item: usize) -> i64 {
        self.db.query_one("SELECT quantity FROM game.items WHERE item_id = $1", &[&self.ships[0].items[item]]).await.unwrap().get("quantity")
    }
    pub async fn inventory(&self) -> Vec<(i64, i32, i64, i64, i32, i64)> {
        let owners: Vec<_> = self.ships.iter().map(|f| f.character).collect();
        self.db.query("SELECT item_id, type_id, owner_id, location_id, flag_id, quantity FROM game.items WHERE owner_id = ANY($1) ORDER BY item_id", &[&owners]).await.unwrap().iter()
            .map(|r| (r.get("item_id"), r.get("type_id"), r.get("owner_id"), r.get("location_id"), r.get("flag_id"), r.get("quantity"))).collect()
    }
    pub async fn wait_ready(&self, trace: &crate::space::Ball, ty: i32) {
        let attrs = attributes::Attributes::read(self.sde.types.get(ty).unwrap()).unwrap();
        let spool = attrs.spool_seconds.unwrap();
        assert_eq!(field(trace, "ownerID"), &Value::Int(self.ships[0].character));
        assert_eq!(field(trace, "activate_comp_durationSeconds"), &Value::Int(spool));
        let ready = field(trace, "component_activate").items().unwrap()[1].as_int().unwrap();
        assert_eq!(field(trace, "component_activate"), &Value::tuple([Value::Bool(false), Value::Int(ready)]));
        let expires = field(trace, "component_decay").as_int().unwrap();
        assert_eq!(expires - ready, infinity_core::time::filetime_ticks_from_seconds(900 - spool));
        assert!(self.world.after(self.source, infinity_core::time::seconds_to_ms(spool as f64 + 1.0)).await);
        let ball = self.world.ball(self.source, trace.id).await.unwrap();
        assert_eq!(field(&ball, "component_activate"), &Value::tuple([Value::Bool(true), Value::Int(ready)]));
    }
    pub async fn finish(mut self) {
        for (cancel, dropped, task) in self.runs.drain(..) {
            cancel.send(()).expect("original owner remains running until teardown");
            dropped.await.expect("original owner run is dropped before teardown");
            task.await.unwrap().unwrap();
        }
        self.peers.clear();
        for ship in self.ships { crate::services::fleets::lifecycle::leave(&self.world, ship.character); shared::cleanup_ship(&self.db, Some(&self.world), ship).await.unwrap(); }
    }
}
pub(super) fn field<'a>(ball: &'a crate::space::Ball, key: &str) -> &'a Value {
    &ball.slim.iter().find(|(name, _)| *name == key).unwrap().1
}
