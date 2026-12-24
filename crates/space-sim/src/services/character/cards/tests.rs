//! Real userSvc card flows against the dedicated game database and live outbox.
use super::*;
use crate::{db::Db, services::{self, tests::fixture}};
use infinity_core::consts::containers::FLAG_LOCKED;
#[path = "../../tests/card_wormhole_capture.rs"]
mod capture;

struct Scenario {
    db: Db,
    pilot: fixture::Fixture,
    client: Client,
    _peer: tokio::net::TcpStream,
    notices: tokio::sync::mpsc::UnboundedReceiver<(String, Vec<Value>)>,
    station: i64,
}
impl Scenario {
    async fn new() -> Self {
        crate::tests::init_config();
        let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
        let pilot = fixture::create(&db).await.unwrap();
        let (mut client, peer) = services::tests::client(db.clone(), pilot.character).await;
        client.login.user_id = pilot.account;
        let station = client.sde.map.stations().next().unwrap().station_id;
        db.execute("UPDATE game.characters SET station_id=$2, ship_id=NULL, paperdoll_state=0 WHERE character_id=$1", &[&pilot.character, &station]).await.unwrap();
        client.session.apply(vec![("userid", Value::Int(pilot.account)), ("stationid", Value::Int(station)), ("shipid", Value::None)]);
        let (tx, notices) = tokio::sync::mpsc::unbounded_channel();
        client.world.register_pilot(pilot.character, tx);
        client.world.set_online_session(pilot.character, infinity_core::session::OnlineSession::from_session(&client.session));
        Self { db, pilot, client, _peer: peer, notices, station }
    }
    async fn item(&self, kind: i32, quantity: i64, owner: i64, location: i64, flag: i32) -> i64 {
        self.db.query_one("INSERT INTO game.items(type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES($1,$2,$3,$4,$5,false) RETURNING item_id", &[&kind,&owner,&location,&flag,&quantity]).await.unwrap().get("item_id")
    }
    async fn call(&mut self, method: &str, args: &[Value], expected: CallResult) -> CallResult {
        let kwargs = Value::Dict(vec![]);
        let call = Call { request: None, service: "userSvc", method, args, kwargs: &kwargs, bound: false, bind_params: None };
        let capture = capture::Pending::begin(&self.client, &call, expected, "root-service-dispatch");
        let result = services::dispatch(&mut self.client, &call).await;
        if let Some(capture) = capture { capture.finish(&result); }
        result
    }
    async fn quantity(&self, item: i64) -> Option<i64> {
        self.db.query_opt("SELECT quantity FROM game.items WHERE item_id=$1", &[&item]).await.unwrap().map(|r| r.get("quantity"))
    }
    async fn cleanup(self) {
        self.client.world.unregister_pilot_generation(self.pilot.character, None);
        fixture::cleanup(&self.db, self.pilot).await.unwrap();
        assert_eq!(fixture::remaining(&self.db, self.pilot).await.unwrap(), 0);
    }
}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn rename_card_commits_name_inventory_and_notifications_without_gm_chance() {
    let mut f = Scenario::new().await;
    let result = crate::tests::catch_scenario(async {
        let item = f.item(TYPE_RENAME_CARD, 2, f.pilot.character, f.station, FLAG_HANGAR).await;
        let name = format!("Card Pilot {}", f.pilot.character);
        f.db.execute("UPDATE game.characters SET rename_chances=2 WHERE character_id=$1", &[&f.pilot.character]).await.unwrap();
        assert_eq!(f.call("ActivateRenameCard", &[Value::Int(item), Value::unicode(&name)], Ok(Value::None)).await.unwrap(), Value::None);
        let row = f.db.query_one("SELECT name,rename_chances FROM game.characters WHERE character_id=$1", &[&f.pilot.character]).await.unwrap();
        assert_eq!(row.get::<_,String>("name"), name);
        assert_eq!(row.get::<_,i32>("rename_chances"), 2);
        assert_eq!(f.quantity(item).await, Some(1));
        let mut events = Vec::new();
        while let Ok(notice) = f.notices.try_recv() { events.push(notice); }
        assert!(events.iter().any(|(event,args)| event == "OnRenameChanceByItemChanged" && args.is_empty()));
        assert!(events.iter().any(|(event,_)| event == "OnCfgDataChanged"));
        assert!(events.iter().any(|(event,_)| event == "OnItemChange"));
        assert!(!events.iter().any(|(event,_)| event == "OnRenameChanceByGMChanged"));

        // A manual card activation must settle, rather than overwrite, fuel
        // already spent by the resident actor since its last snapshot.
        let character = f.pilot.character;
        let system = f.client.sde.map.systems().next().unwrap().solar_system_id;
        let hull = f.client.sde.types.iter().find(|ty|
            ty.category_id == Some(infinity_core::consts::CATEGORY_SHIP)
                && ty.capacity.is_some_and(|capacity| capacity > 0.0)).unwrap().type_id;
        let fuel_type = f.client.sde.types.iter().find(|ty|
            ty.group_id == Some(infinity_core::consts::GROUP_ICE_PRODUCT)).unwrap().type_id;
        let ship = infinity_storage::dao::items::creation::positioned(&f.db, hull, character, system, [0.0; 3]).await.unwrap();
        f.db.execute("UPDATE game.characters SET station_id=NULL,solar_system_id=$2,ship_id=$3 WHERE character_id=$1", &[&character,&system,&ship]).await.unwrap();
        let card = f.item(TYPE_RENAME_CARD,2,character,ship,FLAG_CARGO).await;
        let fuel = f.item(fuel_type,5,character,ship,FLAG_CARGO).await;
        let world = f.client.world.clone();
        world.system(system).await.unwrap();
        let row = infinity_storage::dao::items::space_ships::FreeShip {
            item_id: ship, type_id: hull, owner_id: character,
            corporation_id: 1, alliance_id: -1, pos: [0.0; 3],
        };
        let prepared = crate::services::ship::balls::piloted(&f.db,f.client.sde.clone(),&row,character,0.0).await.unwrap();
        world.with(system,move |actor| prepared.install(actor,|actor,ball| actor.add_ship(ball))).await.unwrap();
        fixture::bind_cold(&world,system,hull,&[(character,ship)]).await;
        f.client.session.apply(vec![
            ("stationid",Value::None),("shipid",Value::Int(ship)),
            ("solarsystemid",Value::Int(system)),("solarsystemid2",Value::Int(system)),
        ]);
        world.set_online_session(character,infinity_core::session::OnlineSession::from_session(&f.client.session));
        let sender = f.client.notify_tx.clone();
        world.with(system,move |actor| {
            let membership = actor.combat_membership_generation(ship);
            actor.consume_cargo(ship,character,membership,&[(fuel_type,2)],&sender).unwrap();
            let pending = actor.capture_cargo(&[ship],false);
            assert_eq!(pending.len(),1);
            assert_eq!((pending[0].before.item_id,pending[0].before.quantity,pending[0].remaining),(fuel,5,3));
        }).await.unwrap();
        assert_eq!(f.quantity(fuel).await,Some(5),"cycle debit must still be actor-only before the manual transaction");
        let space_name = format!("Space Pilot {}",character);
        assert_eq!(f.call("ActivateRenameCard",&[Value::Int(card),Value::unicode(&space_name)], Ok(Value::None)).await.unwrap(),Value::None);
        assert_eq!(f.quantity(card).await,Some(1));
        assert_eq!(f.quantity(fuel).await,Some(3),"card activation must preserve and settle the prior cycle debit");
        let profile = f.db.query_one("SELECT name,rename_chances FROM game.characters WHERE character_id=$1",&[&character]).await.unwrap();
        assert_eq!(profile.get::<_,String>("name"),space_name);
        assert_eq!(profile.get::<_,i32>("rename_chances"),2);
        let mut resident = load_items(&f.db,&f.client.sde,ItemQuery::LocationFlags(ship,&[FLAG_CARGO])).await.unwrap();
        world.with(system,move |actor| {
            actor.project_cargo(ship,&mut resident).unwrap();
            assert_eq!(resident.iter().find(|item| item.item_id==fuel).unwrap().quantity,3);
            assert_eq!(resident.iter().find(|item| item.item_id==card).unwrap().quantity,1);
            assert!(actor.capture_cargo(&[ship],false).is_empty(),"settled fuel cannot be spent twice by a later snapshot");
        }).await.unwrap();
        let descriptor = infinity_service::values::item_descriptor();
        let mut space_events = Vec::new();
        while let Ok(notice) = f.notices.try_recv() { space_events.push(notice); }
        let changes: Vec<_> = space_events.iter().filter(|(event,_)| event == "OnItemChange").collect();
        assert_eq!(changes.len(),1);
        assert_eq!(descriptor.get(&changes[0].1[0],"itemID"),Some(Value::Int(card)));
        assert_eq!(descriptor.get(&changes[0].1[0],"quantity"),Some(Value::Int(1)));
        assert_eq!(changes[0].1[1],Value::Dict(vec![(Value::Int(IX_STACK_SIZE),Value::Int(2))]));
        assert!(space_events.iter().any(|(event,args)| event == "OnRenameChanceByItemChanged" && args.is_empty()));
        assert!(!space_events.iter().any(|(event,_)| event == "OnRenameChanceByGMChanged"));
        world.remove_ball(system,ship).await;
        crate::services::combat::forget_ship(ship);
    }).await;
    f.cleanup().await;
    if let Err(error) = result { std::panic::resume_unwind(error); }
}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn rename_card_invalid_name_and_unreachable_assets_never_consume() {
    let mut f = Scenario::new().await;
    let other = fixture::create(&f.db).await.unwrap();
    let result = crate::tests::catch_scenario(async {
        let item = f.item(TYPE_RENAME_CARD, 1, f.pilot.character, f.station, FLAG_HANGAR).await;
        for name in ["!", &f.db.query_one("SELECT name FROM game.characters WHERE character_id=$1", &[&other.character]).await.unwrap().get::<_,String>("name")] {
            assert!(matches!(f.call("ActivateRenameCard", &[Value::Int(item), Value::unicode(name)], Err(infinity_service::call::user_error(messages::MSG_CHAR_NAME_INVALID, vec![]))).await, Err(CallError::User { .. })));
            assert_eq!(f.quantity(item).await, Some(1));
        }
        let name = format!("Card Pilot {}", f.pilot.character);
        for (kind,owner,location,flag) in [
            (TYPE_RENAME_CARD,other.character,f.station,FLAG_HANGAR),
            (TYPE_RENAME_CARD,f.pilot.character,f.station+1,FLAG_HANGAR),
            (TYPE_RENAME_CARD,f.pilot.character,f.station,FLAG_LOCKED),
            (TYPE_RESCULPT_TOKEN,f.pilot.character,f.station,FLAG_HANGAR),
        ] {
            let item = f.item(kind,1,owner,location,flag).await;
            assert!(matches!(f.call("ActivateRenameCard", &[Value::Int(item),Value::unicode(&name)], Err(refuse())).await, Err(CallError::User { .. })));
            assert_eq!(f.quantity(item).await, Some(1));
        }
        assert!(f.notices.try_recv().is_err());
    }).await;
    fixture::cleanup(&f.db, other).await.unwrap();
    f.cleanup().await;
    if let Err(error) = result { std::panic::resume_unwind(error); }
}

#[tokio::test]
#[ignore = "requires a dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn resculpt_cards_grant_persistent_full_editor_and_preserve_pending_permission() {
    for (kind, quantity) in [(TYPE_RESCULPT_TOKEN, 2), (TYPE_BOUND_RESCULPT_TOKEN, 1)] {
        let mut f = Scenario::new().await;
        let result = crate::tests::catch_scenario(async {
            let item = f.item(kind,quantity,f.pilot.character,f.station,FLAG_HANGAR).await;
            let remote = f.item(kind,1,f.pilot.character,f.station+1,FLAG_HANGAR).await;
            let wrong = f.item(TYPE_RENAME_CARD,1,f.pilot.character,f.station,FLAG_HANGAR).await;
            for refused in [remote, wrong] {
                assert!(matches!(f.call("ActivateCharacterReSculpt", &[Value::Int(refused)], Err(refuse())).await, Err(CallError::User { .. })));
                assert_eq!(f.quantity(refused).await,Some(1));
            }
            assert!(f.notices.try_recv().is_err());
            assert_eq!(f.call("ActivateCharacterReSculpt", &[Value::Int(item)], Ok(Value::None)).await.unwrap(), Value::None);
            assert_eq!(f.quantity(item).await, if quantity > 1 { Some(quantity-1) } else { None });
            assert_eq!(characters::recustomization::state(&f.db,f.pilot.character,f.pilot.account).await.unwrap(), Some(recustomization::RESCULPTING));
            let kwargs = Value::Dict(vec![]);
            let call = Call { request: None, service: "charMgr", method: "GetPaperdollState", args: &[], kwargs: &kwargs, bound: false, bind_params: None };
            assert_eq!(services::dispatch(&mut f.client,&call).await.unwrap(), Value::Int(i64::from(recustomization::RESCULPTING)));
            let pending = f.item(kind,1,f.pilot.character,f.station,FLAG_HANGAR).await;
            assert!(matches!(f.call("ActivateCharacterReSculpt", &[Value::Int(pending)], Err(notify_error(messages::character_profile::RECUSTOMIZATION_UNAVAILABLE))).await, Err(CallError::User { .. })));
            assert_eq!(f.quantity(pending).await, Some(1));
            let mut events = Vec::new();
            while let Ok(notice) = f.notices.try_recv() { events.push(notice); }
            assert_eq!(events.iter().filter(|(event,_)| event == "OnCharacterHandler").count(),1);
            assert_eq!(events.iter().filter(|(event,_)| event == "OnItemChange").count(),1);
        }).await;
        f.cleanup().await;
        if let Err(error) = result { std::panic::resume_unwind(error); }
    }
}
