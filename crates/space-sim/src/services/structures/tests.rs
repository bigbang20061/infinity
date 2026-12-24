//! Profile, settings and corpRegistry transactions through client-shaped requests.
use super::{Call, CallResult, Client, settings::resolve_services_for_context};
use crate::{db::Db, services::tests::{client, fixture}};
use infinity_core::consts::{ROLE_DIRECTOR, ROLE_STATION_MANAGER};
use infinity_service::{structure_profiles::{self as kernel, Decision, SettingValue}, values::value_field};
use infinity_storage::dao::structures::{bindings::StructureAccessContext, profiles::settings};
use marshal::Value::{self, Bool, Float, Int, List, Tuple};

async fn rpc(c: &mut Client, method: &str, args: &[Value], corp: Option<i64>) -> CallResult {
    let service = if method == "Anchor" { "structureDeployment" }
    else if method == "CmdTransferCorpAssetOwnership" { "beyonce" }
    else if method == "GetStructureInfo" { "structureDirectory" }
    else if corp.is_some() { "corpRegistry" } else if method.starts_with("Character") {
        "structureSettings"
    } else { "structureProfiles" };
    let bind = if service == "beyonce" { c.session.int("solarsystemid") } else { corp }.map(Int);
    let kwargs = Value::Dict(vec![]);
    let call = Call {
        request: None, service, method, args, kwargs: &kwargs, bound: bind.is_some(), bind_params: bind.as_ref(),
    };
    let result = Box::pin(crate::services::dispatch(c, &call)).await;
    #[cfg(feature = "tests-content")]
    crate::services::tests::capture_call(&call, &result);
    result
}

fn row(setting: i64, value: f64, group: i64) -> Value {
    Tuple(vec![Int(setting), Float(value), Int(group)])
}

mod access;
mod deployed;

async fn exercise(c: &mut Client, corp: i64, actor: i64, manager: i64) {
    let initial = rpc(c, "GetProfiles", &[], None).await.unwrap();
    let [default] = initial.items().unwrap() else { panic!("expected a single default") };
    assert_eq!(value_field(default, "isDefault"), Some(&Bool(true)));
    let default = value_field(default, "profileID").unwrap().as_int().unwrap();
    let seeded = settings::list(&c.db, default).await.unwrap();
    let [dock] = seeded.as_slice() else { panic!("expected docking only") };
    assert_eq!((dock.setting_id, &dock.value), (19, &None));
    assert!(rpc(c, "DeleteProfile", &[Int(default)], None).await.is_err());
    let id = rpc(c, "CreateProfile", &[Value::unicode("  abc  "), Value::unicode("")], None).await.unwrap().as_int().unwrap();
    assert_eq!(rpc(c, "GetProfileSettings", &[Int(id)], None).await.unwrap(), Value::Dict(vec![]));
    rpc(c, "UpdateProfile", &[Int(id), Value::unicode("界".repeat(30)), Value::unicode("description")], None).await.unwrap();
    let group: i64 = c.db.query_one("INSERT INTO game.access_groups (creator_id,name) VALUES ($1,'public') RETURNING group_id", &[&actor]).await.unwrap().get("group_id");
    c.db.execute("INSERT INTO game.access_group_members (group_id,member_id,membership_type) VALUES ($1,0,0)", &[&group]).await.unwrap();
    let own = dock.group_id;
    let data = List(vec![row(4, 2.0, own), row(4, 0.0, group), row(19, 0.0, own), row(29, 2.75, group)]);
    Box::pin(access::save_and_notify(c, manager, id, data)).await;
    let before = rpc(c, "GetProfileSettings", &[Int(id)], None).await.unwrap();
    let Value::Dict(fields) = &before else { panic!("settings not keyed by ID") };
    let docking = &fields.iter().find(|(key, _)| key == &Int(19)).unwrap().1.items().unwrap()[0];
    assert_eq!(value_field(docking, "value"), Some(&Float(0.0)));
    assert_eq!(value_field(docking, "groupID"), Some(&Int(own)));
    for bad in [row(4, 2.01, group), row(19, 1.0, group), row(4, 1.0, own), row(4, 1.0, i64::MAX), row(24, 0.0, group)] {
        assert!(rpc(c, "SaveProfileSettings", &[Int(id), List(vec![row(4, 5.0, own), bad])], None).await.is_err());
    }
    assert_eq!(rpc(c, "GetProfileSettings", &[Int(id)], None).await.unwrap(), before);
    // Exercise rollback *after* the DELETE, not just preflight rejection.
    let rollback: CallResult = c.db.transaction(|tx, _: &mut ()| Box::pin(async move {
        assert!(settings::replace(tx, id, &[]).await?);
        assert!(settings::list(tx, id).await?.is_empty());
        Err(infinity_service::call::notify_error(infinity_core::messages::structures::INVALID_SETTING))
    }), |value, ()| std::future::ready(Ok(value))).await;
    assert!(matches!(rollback, Err(infinity_service::call::CallError::User { .. })));
    assert_eq!(rpc(c, "GetProfileSettings", &[Int(id)], None).await.unwrap(), before);
    let copy = rpc(c, "DuplicateProfile", &[Int(id)], None).await.unwrap().as_int().unwrap();
    assert_eq!(rpc(c, "GetProfileSettings", &[Int(copy)], None).await.unwrap(), before);
    rpc(c, "SetDefaultProfile", &[Int(copy)], None).await.unwrap();
    assert!(rpc(c, "DeleteProfile", &[Int(copy)], None).await.is_err());
    rpc(c, "DeleteProfile", &[Int(default)], None).await.unwrap();
    assert!(rpc(c, "ChangeProfiles", &[List(vec![Int(1), Int(1), Int(2)]), Int(id)], None).await.is_err());

    let subject = kernel::load_subject(&c.db, actor).await.unwrap().unwrap();
    let mut context = StructureAccessContext { structure_id: 1, type_id: 35832, owner_corp_id: corp, profile_id: id,
        solar_system_id: 30000142, services_available: true, online_service_ids: vec![1, 5, 10, 22, 30] };
    let resolved = resolve_services_for_context(&c.db, &subject, &context, &c.sde).await.unwrap();
    assert_eq!(resolved[&5], Some(SettingValue::PercentBasisPoints(0)));
    assert_eq!(resolved[&22], Some(SettingValue::PercentBasisPoints(275)));
    assert_eq!(resolved.keys().copied().collect::<Vec<_>>(), [1, 5, 20, 21, 22]);
    context.services_available = false;
    assert!(resolve_services_for_context(&c.db, &subject, &context, &c.sde).await.unwrap().is_empty());
    c.db.execute("INSERT INTO game.access_group_members (group_id,member_id,membership_type) VALUES ($1,$2,3)", &[&group, &actor]).await.unwrap();
    assert_eq!(kernel::evaluate(&c.db, &subject, corp, id, 4).await.unwrap(), Decision::Allowed { value: Some(SettingValue::PercentBasisPoints(200)) });
    assert_eq!(kernel::evaluate(&c.db, &subject, corp, id, 29).await.unwrap(), Decision::Denied);
    c.db.execute("DELETE FROM game.access_groups WHERE group_id=$1", &[&group]).await.unwrap();
    assert_eq!(settings::list(&c.db, copy).await.unwrap().len(), 2);
    rpc(c, "SaveProfileSettings", &[Int(id), List(vec![])], None).await.unwrap();
    assert_eq!(kernel::evaluate(&c.db, &subject, corp, id, 19).await.unwrap(), Decision::Denied);
    assert_eq!(kernel::dockable_profile_ids(&c.db, &subject, &[(corp, id), (corp, copy)]).await.unwrap().into_iter().collect::<Vec<_>>(), [copy]);

    assert_eq!(rpc(c, "GetStructureReinforceDefault", &[], Some(corp)).await.unwrap(), Tuple(vec![Int(255), Int(18)]));
    rpc(c, "SetStructureReinforceDefault", &[Int(23)], Some(corp)).await.unwrap();
    rpc(c, "RegisterNewAcceptStructureSettings", &[Bool(true)], Some(corp)).await.unwrap();
    assert!(rpc(c, "SetStructureReinforceDefault", &[Int(24)], Some(corp)).await.is_err());
    assert!(rpc(c, "GetStructureReinforceDefault", &[], Some(corp + 1)).await.is_err());
    c.db.execute("UPDATE game.characters SET corp_roles=$2 WHERE character_id=$1", &[&actor, &ROLE_STATION_MANAGER]).await.unwrap();
    assert!(rpc(c, "RegisterNewAcceptStructureSettings", &[Bool(false)], Some(corp)).await.is_err());
    assert_eq!(rpc(c, "GetStructureReinforceDefault", &[], Some(corp)).await.unwrap(), Tuple(vec![Int(255), Int(23)]));
    c.db.execute("UPDATE game.characters SET corp_roles=0 WHERE character_id=$1", &[&actor]).await.unwrap();
    assert_eq!(rpc(c, "DoesMyCorpAcceptStructures", &[], Some(corp)).await.unwrap(), Bool(true));
    assert!(rpc(c, "GetProfiles", &[], None).await.is_err());
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn structure_profile_transactions() {
    crate::tests::init_config();
    let db = Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let pilot = fixture::create(&db).await.unwrap();
    let actor = pilot.character;
    let corp: i64 = db.query_one("INSERT INTO game.corporations (name,ticker,ceo_id,creator_id,station_id,created) VALUES ('profile-' || nextval('game.corporations_corporation_id_seq')::text,'SP' || currval('game.corporations_corporation_id_seq')::text,$1,$1,1,1) RETURNING corporation_id", &[&actor]).await.unwrap().get("corporation_id");
    db.execute("UPDATE game.characters SET corporation_id=$1,corp_roles=$3 WHERE character_id=$2", &[&corp, &actor, &ROLE_DIRECTOR]).await.unwrap();
    let observer = fixture::create(&db).await.unwrap();
    let manager = observer.character;
    db.execute("UPDATE game.characters SET corporation_id=$1,corp_roles=$3 WHERE character_id=$2", &[&corp, &manager, &ROLE_STATION_MANAGER]).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        let (mut c, _peer) = client(test_db, actor).await;
        c.session.apply(vec![("corpid", Int(corp)), ("corprole", Int(ROLE_DIRECTOR))]);
        fixture::organization_content(&c.db, &c.sde, &c.world).await;
        Box::pin(exercise(&mut c, corp, actor, manager)).await;
    }).await;
    db.execute("DELETE FROM game.structure_profiles WHERE owner_corp_id=$1", &[&corp]).await.unwrap();
    db.execute("DELETE FROM game.access_groups WHERE creator_id IN ($1,$2)", &[&corp, &actor]).await.unwrap();
    db.execute("UPDATE game.characters SET corporation_id=1 WHERE character_id IN ($1,$2)", &[&actor, &manager]).await.unwrap();
    fixture::cleanup(&db, observer).await.unwrap();
    db.execute("DELETE FROM game.corporations WHERE corporation_id=$1", &[&corp]).await.unwrap();
    fixture::cleanup(&db, pilot).await.unwrap();
    result.unwrap();
}
