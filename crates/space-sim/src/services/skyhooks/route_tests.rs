//! Legacy orbital settings, bound personal cargo and transactional PI transfers.
//! Database scenarios use the existing isolated player fixture; no production
//! rows are modified to manufacture an internal failure.
use marshal::Value;
use infinity_service::{call::{Call, CallError}, values::{keyval, value_field}};
use infinity_storage::dao::skyhooks::SettingsRow;
use super::planet_orbital_registry_broker::{decode, encode};

#[test]
fn orbital_settings_submit_round_trips_all_tax_bands_and_access_fields() {
    let settings = SettingsRow { item_id: 101, reinforce_hour: 17,
        tax_rates: [Some(0.01), Some(0.02), None, Some(0.04), Some(0.05), Some(0.06), Some(0.07)],
        standing: -5.0, allow_alliance: true, allow_standings: false, take_acl: Some(102) };
    // ApplyAttributes unpacks exactly six fields, then Submit wraps the seven
    // tax fields in a KeyVal and sends the orbital ID before those six fields.
    let result = encode(&settings);
    let Value::Tuple(fields) = result else { panic!("settings must be a tuple") };
    assert_eq!(fields.len(), 6);
    let taxes = &fields[1];
    assert_eq!(value_field(taxes, "standingHorrible"), Some(&Value::None));
    assert_eq!(value_field(taxes, "standingHigh"), Some(&Value::Float(0.07)));
    let mut args = vec![Value::Int(settings.item_id)];
    args.extend(fields);
    let updated = decode(&args).unwrap();
    assert_eq!(updated.item_id, settings.item_id);
    assert_eq!(updated.reinforce_hour, settings.reinforce_hour);
    assert_eq!(updated.tax_rates, settings.tax_rates);
    assert_eq!(updated.standing, settings.standing);
    assert_eq!((updated.allow_alliance, updated.allow_standings, updated.take_acl), (true, false, Some(102)));
    args[2] = keyval([("corporation", Value::Float(0.1))]);
    assert!(matches!(decode(&args), Err(CallError::User { .. })), "a partial tax update must not erase standing bands");
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn pi_import_export_refuses_without_items_wallet_or_notifications() {
    use crate::services::{self, tests::fixture};
    use infinity_core::consts::FLAG_HANGAR;
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = fixture::create(&db).await.unwrap();
    let (mut client, _peer) = services::tests::client(db.clone(), owner.character).await;
    let result = crate::tests::catch_scenario(async {
        let station = client.sde.map.stations().find(|row| row.solar_system_id.is_some()).unwrap().station_id;
        let ty = fixture::market_type_ids(&client.sde).next().unwrap();
        let item = infinity_storage::dao::items::transfers::insert(&db, ty, owner.character, station, FLAG_HANGAR, 10).await.unwrap();
        client.session.apply(vec![("stationid", Value::Int(station))]);
        let before = fixture::market_fingerprint(&db, &[owner.character], &[owner.character]).await.unwrap();
        let params = Value::tuple([Value::Int(item)]);
        let args = [Value::Int(1), Value::Dict(vec![(Value::Int(item), Value::Int(5))]), Value::Dict(vec![(Value::Int(i64::from(ty)), Value::Int(3))]), Value::Float(0.1)];
        let kwargs = Value::None;
        let call = Call { request: None, service: "invInventory", method: "ImportExportWithPlanet", args: &args, kwargs: &kwargs, bound: true, bind_params: Some(&params) };
        let (tx, mut notifications) = tokio::sync::mpsc::unbounded_channel();
        client.notify_tx = tx;
        client.outbox.clear();
        assert!(matches!(services::dispatch(&mut client, &call).await, Err(CallError::User { dict, .. })
            if dict.iter().any(|(key,value)| key == "notify" && value == &Value::unicode(infinity_core::messages::STRUCTURE_OPERATION_INVALID))));
        assert_eq!(fixture::market_fingerprint(&db, &[owner.character], &[owner.character]).await.unwrap(), before);
        assert!(client.outbox.is_empty());
        assert!(notifications.try_recv().is_err());
    }).await;
    fixture::cleanup(&db, owner).await.unwrap();
    if let Err(error) = result { std::panic::resume_unwind(error); }
}

#[cfg(all(feature="tests-content",feature="tests-gateway"))]
pub(crate) fn capture_activation(args: &[Value]) {
    crate::services::tests::capture_notice("OnSkyhookFirstActivation", args);
}

/// Called by the Hub flow after actual acquisition, activation and approach.
#[cfg(all(feature="tests-content",feature="tests-gateway"))]
pub(crate) async fn personal_exchange(r:&super::model::Resources,me:infinity_service::identity::Identity,root:i64) {
    use crate::services::{self,customs::bays};
    use infinity_core::{consts::{ACCOUNT_CASH,FLAG_CARGO,FLAG_HANGAR},isk::IskAmount,time::filetime_now};
    use infinity_storage::dao::{items::{loading::{load_items,ItemQuery},transfers},
        planetary::{network,save,Goods,Network,Pin},skyhooks,wallets::{characters as cash,journal}};
    use Value::{Int,Float,Dict};
    use std::collections::BTreeMap;

    async fn rpc(c:&mut crate::client::Client,bind:&Value,method:&str,args:&[Value])->infinity_service::call::CallResult {
        let service=if method=="GetTaxRate" {"planetOrbitalRegistryBroker"} else {services::inventory::INVENTORY};
        let call=Call{request:None,service,method,args,kwargs:&Value::None,bound:true,bind_params:Some(bind)};
        let result = Box::pin(services::dispatch(c,&call)).await;
        if result.is_ok() && matches!(method, "GetTaxRate" | "ImportExportWithPlanet") {
            services::tests::capture_call(&call, &result);
        }
        result
    }

    let db=&r.db;
    let owner=me.char_id;
    let ship=me.ship_id.unwrap();
    let row=skyhooks::read(db,root).await.unwrap().unwrap();
    let planet=row.planet_id;
    let system=row.system_id;
    let stock=skyhooks::stocks(db,root).await.unwrap();
    let (mut c,_peer)=services::tests::client_with_sde(db.clone(),owner,r.sde.clone()).await;
    c.world=r.world.clone();
    c.session.apply(vec![("shipid",Int(ship)),("corpid",Int(me.corp_id)),
        ("solarsystemid",Int(system)),("solarsystemid2",Int(system))]);
    let (sender,mut notices)=tokio::sync::mpsc::unbounded_channel();
    c.world.register_pilot(owner,sender);
    let inv=Value::tuple([Int(root)]);
    let hold=Value::tuple([Int(ship)]);
    let silo=row.silo_id.unwrap();
    assert!(bays::bind(&c,root).await.unwrap());
    assert!(bays::bind(&c,silo).await.is_err());
    assert!(rpc(&mut c,&Value::tuple([Int(silo)]),"List",&[]).await.is_err());
    assert!(rpc(&mut c,&inv,"TrashItems",&[]).await.is_err());
    c.session.apply(vec![("solarsystemid",Int(system+1)),("solarsystemid2",Int(system+1))]);
    assert!(rpc(&mut c,&inv,"List",&[]).await.is_err());
    c.session.apply(vec![("solarsystemid",Int(system)),("solarsystemid2",Int(system))]);

    let inherited=load_items(db,ItemQuery::OwnerLocationFlag(owner,root,FLAG_HANGAR)).await.unwrap();
    let before=rpc(&mut c,&inv,"GetCapacity",&[]).await.unwrap();
    let Some(Float(used))=value_field(&before,"used") else {panic!("missing personal volume")};
    let original=skyhooks::settings::read(db,root).await.unwrap().unwrap();
    let mut settings=original.clone();
    settings.allow_standings=true;
    settings.standing=-10.;
    settings.tax_rates=[Some(0.1);7];
    assert!(skyhooks::settings::save(db,&settings).await.unwrap());
    let quote=rpc(&mut c,&Int(system),"GetTaxRate",&[Int(root)]).await.unwrap();
    assert_eq!(quote,Float(0.1));
    let ty=2867;
    let port=*r.sde.planetary.pins.iter().filter(|(_,v)|v.group_id==infinity_sde::planetary::GROUP_SPACEPORT)
        .map(|(id,_)|id).min().unwrap();
    let pin=Pin{pin_id:ship,type_id:port,contents:Goods::from([(ty,2)]),..Default::default()};
    let colony=Network{owner,planet,time:filetime_now(),pins:BTreeMap::from([(ship,pin)]),..Default::default()};
    assert!(save::delta(db,&Network::default(),&colony).await.unwrap());
    let stack=transfers::insert(db,ty,owner,ship,FLAG_CARGO,3).await.unwrap();
    assert_eq!(rpc(&mut c,&inv,"Add",&[Int(stack),Int(ship)]).await.unwrap(),Int(stack));
    if std::env::var("INFINITY_FW_NATIVE_CAPTURE").as_deref() == Ok("1") {
        println!("SKYHOOK_PI {root} {system} {planet} {owner} {ship} {stack} {ty}");
    }
    let transfer=|rate|[Int(ship),Dict(vec![(Int(stack),Int(2))]),Dict(vec![(Int(i64::from(ty)),Int(1))]),rate];
    while notices.try_recv().is_ok() {}
    let initial=cash::balance(db,owner).await.unwrap();
    let short=IskAmount::from_whole_isk(150_000).unwrap();
    cash::set(db,owner,short).await.unwrap();
    assert!(matches!(rpc(&mut c,&inv,"ImportExportWithPlanet",&transfer(Float(0.11))).await,
        Err(CallError::User{msg,..}) if msg=="TaxChanged"));
    // Enough for the first direction only. Neither journal nor goods may leak.
    assert!(rpc(&mut c,&inv,"ImportExportWithPlanet",&transfer(quote.clone())).await.is_err());
    assert_eq!(cash::balance(db,owner).await.unwrap(),short);
    assert_eq!(load_items(db,ItemQuery::Id(stack)).await.unwrap()[0].quantity,3);
    assert_eq!(network::load(db,owner,planet).await.unwrap().unwrap().pins[&ship].contents[&ty],2);
    while let Ok((event,_))=notices.try_recv(){
        assert!(!matches!(event.as_str(),"OnItemChange"|"OnMajorPlanetStateUpdate"|"OnAccountChange"));
    }
    cash::set(db,owner,IskAmount::from_whole_isk(1_000_000).unwrap()).await.unwrap();
    assert_eq!(rpc(&mut c,&inv,"ImportExportWithPlanet",&transfer(quote)).await.unwrap(),Value::None);
    assert_eq!(cash::balance(db,owner).await.unwrap().wire_isk(),760_000.);
    let mut events=Vec::new();
    while let Ok((event,args))=notices.try_recv(){
        if event=="OnMajorPlanetStateUpdate" {
            assert_eq!(args,[Int(planet)]);
            services::tests::capture_notice(&event, &args);
        }
        if matches!(event.as_str(),"OnMajorPlanetStateUpdate"|"OnItemChange"){events.push(event);}
    }
    events.sort();
    assert_eq!(events,["OnItemChange","OnItemChange","OnMajorPlanetStateUpdate"]);
    let ledger=journal::list(db,row.corporation_id,Some(ACCOUNT_CASH),journal::Period::Since(0)).await.unwrap();
    let mut credits=ledger.iter().filter(|e|e.reference_id==planet).map(|e|{
        assert_eq!((e.owner1,e.owner2),(owner,row.corporation_id));
        (e.entry_type_id,e.amount.wire_isk())
    }).collect::<Vec<_>>();
    credits.sort_by_key(|e|e.0);
    assert_eq!(credits,[(96,120_000.),(97,120_000.)]);
    let saved=network::load(db,owner,planet).await.unwrap().unwrap();
    assert_eq!(saved.pins[&ship].contents[&ty],3);

    settings.tax_rates=[None;7];
    assert!(skyhooks::settings::save(db,&settings).await.unwrap());
    assert_eq!(rpc(&mut c,&Int(system),"GetTaxRate",&[Int(root)]).await.unwrap(),Value::None);
    let mut rows=load_items(db,ItemQuery::OwnerLocationFlag(owner,root,FLAG_HANGAR)).await.unwrap();
    rows.retain(|v|!inherited.iter().any(|i|i.item_id==v.item_id));
    assert_eq!(rows.iter().map(|v|v.quantity).sum::<i64>(),2);
    let other=rows.iter().find(|v|v.item_id!=stack).unwrap().item_id;
    let merge=Value::List(vec![Value::tuple([Int(stack),Int(other),Int(1)])]);
    for (method,args) in [
        ("ImportExportWithPlanet",transfer(Float(0.11)).to_vec()),
        ("StackAll",vec![]),("MultiMerge",vec![merge,Int(root)])] {
        assert!(matches!(rpc(&mut c,&inv,method,&args).await,Err(CallError::User{msg,..}) if msg=="PortStandingCheckFail"));
    }
    let capacity=rpc(&mut c,&inv,"GetCapacity",&[]).await.unwrap();
    assert_eq!(value_field(&capacity,"capacity"),Some(&Float(35_000.)));
    assert_eq!(value_field(&capacity,"used"),Some(&Float(*used+100.)));
    let listed=rpc(&mut c,&inv,"List",&[]).await.unwrap();
    assert_eq!(listed.items().unwrap().len(),inherited.len()+2);
    let ids=Value::List(vec![Int(stack),Int(other)]);
    rpc(&mut c,&hold,"MultiAdd",&[ids,Int(root)]).await.unwrap();
    assert!(matches!(rpc(&mut c,&inv,"Add",&[Int(stack),Int(ship)]).await,
        Err(CallError::User{msg,..}) if msg=="PortStandingCheckFail"));
    let returned=load_items(db,ItemQuery::Ids(&[stack,other])).await.unwrap();
    assert_eq!(returned.len(),2);
    for item in returned {
        assert_eq!((item.owner_id,item.location_id,item.flag_id,item.quantity),(owner,ship,FLAG_CARGO,1));
    }
    assert_eq!(rpc(&mut c,&inv,"GetCapacity",&[]).await.unwrap(),before);
    assert_eq!(skyhooks::stocks(db,root).await.unwrap(),stock);
    assert!(save::abandon(db,&saved).await.unwrap());
    assert!(skyhooks::settings::save(db,&original).await.unwrap());
    cash::set(db,owner,initial).await.unwrap();
    c.world.unregister_pilot_generation(owner,None);
}
