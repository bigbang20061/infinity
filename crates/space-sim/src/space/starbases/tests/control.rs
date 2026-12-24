//! Exercise the actual scene stream, SDE, ship fit and projection state.
use super::*;
use crate::services::{starbases::control::{Operator,OPERATOR},fit::Fit,combat::groups_health::{Condition,ShipStats}};
use crate::space::SceneDelivery;
use infinity_storage::dao::items::loading::Item;
use infinity_dogma::Key;

pub(in crate::space::starbases) fn charge()->Item {
    Item{item_id:777,type_id:193,owner_id:98_000_001,location_id:501,flag_id:27,quantity:3,
        singleton:false,group_id:83,category_id:8,custom_info:None,binding_owner:None}
}



// These are the scene results returned by posMgr and dogmaIM, not socket packets.
fn scene_reply(method: &str, args: &[i64], reply: Option<Value>, expected: Value) {
    let value = reply.unwrap();
    assert_eq!(value, expected);
    println!("POS_NATIVE {}", serde_json::json!({
        "method":method, "args":args, "marshal":marshal::dumps(&value)
    }));
}

#[tokio::test]
#[ignore="requires full SDE and INFINITY_TEST_DATABASE_URL"]
async fn session_skill_obo_effect_and_tower_revocation() {
    crate::tests::init_config();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde=crate::tests::shared_sde(&db).await;
    let row=active();
    let mut s=System::new(row.system_id,Arc::default(),1000);
    s.projection_sde=Some(sde.clone());
    s.install_starbase(row.clone(),10.,1000.,100.).unwrap();
    let ship=pilot(&mut s,&row,[15015.,0.,0.]);
    let p=Operator{character:201,ship,corp:row.corp_id,session:901};
    let (notify,_receiver)=tokio::sync::mpsc::unbounded_channel();
    s.registry.register_pilot(p.character,notify);
    let mut session=infinity_core::session::OnlineSession{character_id:p.character,user_id:None,session_id:p.session,
        ship_id:Some(ship),station_id:None,system_id:Some(row.system_id),corporation_id:Some(row.corp_id),
        corp_account_key:None,alliance_id:None,faction_id:None,fleet_id:None,role:0,corporation_role:OPERATOR};
    s.registry.set_online_session(p.character,Some(session.clone()));
    let (tx,mut rx)=tokio::sync::mpsc::unbounded_channel();
    let (done,_ready)=tokio::sync::oneshot::channel();
    assert!(s.observe(p.character,ship,tx,done));
    s.tick_with_collisions(2000,false);
    for (id,x) in [(501,30000.),(502,50000.)]{
        s.apply_facility(Facility{item_id:id,type_id:16631,tower_id:Some(row.item_id),position:[x,0.,0.],
            corp_id:row.corp_id,alliance_id:row.alliance_id,system_id:row.system_id,phase:"online".into(),
            started_ms:None,due_ms:None,generation:1,version:1,usage:[0;3],hp:[1.;3]},false).unwrap();
    }
    let fit=Fit::for_space_type(sde.clone(),587,vec![]);
    let condition=Condition{stats:ShipStats{max:[100.;3],resonance:[[1.;4];3],shield_tau_ms:1000.,shield_uniformity:1.},
        now:[100.;3],shield_at:infinity_core::time::filetime_now()};
    s.install_condition(ship,condition,fit);
    assert!(s.battery_lease(p,501,1,true).is_none());
    let dogma=&mut s.actor_combat.get_mut(&ship).unwrap().fit.dogma;
    let mut skill=dogma.nodes()[&Key::Ship].clone();
    skill.type_id=3373;
    skill.location=infinity_dogma::Location::Char;
    skill.data_position=sde.types.position(3373);
    skill.level=Some(1);
    dogma.insert_node(Key::Skill(3373),skill);
    assert_eq!(s.battery_lease(p,501,1,true),Some(Value::None));
    assert_eq!(s.battery_lease(p,501,1,true),Some(Value::None));
    assert!(s.battery_lease(p,502,1,true).is_none());
    assert!(s.battery_lease(Operator{session:902,..p},501,1,false).is_none());
    assert!(s.battery_lease(p,501,0,false).is_none());
    session.corporation_role=0;
    s.registry.set_online_session(p.character,Some(session.clone()));
    s.check_controllers();
    assert!(s.battery_controller(501).is_none());
    session.corporation_role=OPERATOR;
    s.registry.set_online_session(p.character,Some(session));
    // Manually unlock and return control before the next lease is revoked by the tower.
    scene_reply("AssumeStructureControl", &[501], s.battery_lease(p,501,1,true), Value::None);
    scene_reply("AddTargetOBO", &[501,502], s.battery_target(p,501,502,true),
        Value::tuple([Value::Bool(true),Value::list([])]));
    for tick in 3..=90 {s.tick_with_collisions(tick*1000,false);}
    let mut target_event = |what: &str| {
        while let Ok(delivery) = rx.try_recv() {
            if let SceneDelivery::Notify { event, args } = delivery {
                if event == "OnTargetOBO" {
                    assert_eq!(args, [Value::str(what), Value::Int(501), Value::Int(502), Value::None]);
                    println!("POS_NATIVE {}", serde_json::json!({
                        "method":event, "marshal":marshal::dumps(&Value::tuple(args))
                    }));
                    return;
                }
            }
        }
        panic!("missing OnTargetOBO {what}");
    };
    target_event("add");
    scene_reply("AddTargetOBO", &[501,502], s.battery_target(p,501,502,true),
        Value::tuple([Value::Bool(false),Value::list([Value::Int(502)])]));
    scene_reply("RemoveTargetOBO", &[501,502], s.battery_target(p,501,502,false), Value::None);
    target_event("lost");
    scene_reply("RelinquishStructureControl", &[501], s.battery_lease(p,501,1,false), Value::None);
    assert!(s.battery_controller(501).is_none());
    assert_eq!(s.battery_lease(p,501,1,true),Some(Value::None));
    assert_eq!(s.battery_target(p,501,502,true),Some(Value::tuple([Value::Bool(true),Value::list([])])));
    assert!(s.battery_start(p,501,1086,502,1,charge()).is_none());
    for tick in 91..=178 {s.tick_with_collisions(tick*1000,false);}
    assert_eq!(s.battery_target(p,501,502,true),Some(Value::tuple([Value::Bool(false),Value::list([Value::Int(502)])])));
    assert!(s.battery_start(p,501,1199,502,1,charge()).is_none());
    assert!(s.battery_debits(None).is_empty());
    assert!(s.battery_start(p,501,1086,502,1,charge()).is_some());
    assert!(s.balls[&502].health[0]<1.);
    assert_eq!(s.battery_debits(None)[&777].quantity,Some(2));
    s.apply_starbase(row.clone(),true).unwrap();
    assert!(!s.battery_running(501));
    assert!(s.battery_controller(501).is_none());
    let mut notifications=vec![];
    while let Ok(delivery)=rx.try_recv(){
        if let SceneDelivery::Notify{event,args}=delivery {
            if event=="OnTargetOBO" {assert_eq!(args[1..],[Value::Int(501),Value::Int(502),Value::None]);notifications.push(args[0].clone());}
            if event=="OnGodmaShipEffect" {notifications.push(args[3].clone());}
        }
    }
    assert_eq!(notifications,[Value::str("add"),Value::Bool(true),Value::Bool(false),Value::str("lost")]);

}
