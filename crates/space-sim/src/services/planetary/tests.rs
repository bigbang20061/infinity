//! Behavioral coverage for clientPlanet.py and baseColony.py. Synthetic recipes
//! exercise deterministic time; dedicated PostgreSQL tests roll back real game.pi_* writes.
//! Native rendering is outside these consumers.
use super::*;
use infinity_service::values::value_field;

fn factory()->(Sde,Network){
    let mut sde=infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES,crate::tests::SUPER_WEAPON_CONTENT);
    for (ty,group) in [(1,pi::GROUP_PROCESSOR),(2,pi::GROUP_SPACEPORT)]{
        sde.planetary.pins.insert(ty,pi::Pin{planet_type_id:1,group_id:group,cpu:0.,power:0.,capacity:10.,base_price:0.});
    }
    for ty in [3,4]{sde.planetary.commodities.insert(ty,pi::Commodity{volume:0.005,export_tax:5.});}
    sde.planetary.schematics.insert(7,pi::Schematic{cycle_seconds:1,pins:BTreeSet::from([1]),inputs:Goods::from([(3,2)]),outputs:Goods::from([(4,1)])});
    let mut n=Network::default();
    n.pins.insert(1,Pin{pin_id:1,type_id:1,schematic_id:Some(7),contents:Goods::from([(3,2)]),..Default::default()});
    n.pins.insert(2,Pin{pin_id:2,type_id:2,contents:Goods::from([(3,4)]),..Default::default()});
    for (id,path,t,q) in [(8,vec![1,2],4,1),(9,vec![2,1],3,2)]{
        n.routes.insert(id,Route{route_id:id,path,commodity_type_id:t,quantity:q});
    }
    n.links.insert((1,2),0);
    (sde,n)
}

#[test]
fn processor_delivers_before_refill_and_catchup_is_partition_independent(){
    let (sde,mut split)=factory();
    let mut once=split.clone();
    simulation::advance(&sde,&mut split,FILETIME_SECOND).unwrap();
    assert!(split.pins[&1].active);
    assert_eq!(split.pins[&2].contents,Goods::from([(3,2)]));
    simulation::advance(&sde,&mut split,FILETIME_SECOND+1).unwrap();
    assert_eq!(split.pins[&2].contents,Goods::from([(4,1)]));
    simulation::advance(&sde,&mut split,FILETIME_DAY).unwrap();
    simulation::advance(&sde,&mut once,FILETIME_DAY).unwrap();
    assert_eq!(split,once);
    assert!(!once.pins[&1].active);
    assert_eq!(once.pins[&2].contents,Goods::from([(4,3)]));
}

#[test]
fn temporary_category_and_coordinate_boundaries_are_strict(){
    let id=Value::tuple([int(1),int(9)]);
    assert_eq!(commands::temporary(&id,1).unwrap(),9);
    assert!(commands::temporary(&id,2).is_err());
    assert!(commands::temporary(&int(-9),1).is_err());
    assert!(wire::point(&Value::Float(f64::NAN),&int(0)).is_err());
    assert!(wire::goods(&Value::Dict(vec![(int(1),int(2)),(int(1),int(1))])).is_err());
    assert_eq!(ecu::duration(0.01).unwrap(),(FILETIME_HOUR/4,4));
    assert_eq!(ecu::duration(0.05).unwrap(),(4*FILETIME_HOUR,84));
    assert!(ecu::duration(0.051).is_err());
}

#[test]
fn metadata_omits_absent_network_and_public_pins_never_contain_cargo(){
    let (sde,n)=factory();
    let planet=Planet{id:55,system:56,ty:1,radius:123.5,index:Some(3)};
    let empty=wire::info(Some(planet),None,&sde).unwrap();
    assert!(value_field(&empty,"pins").is_none());
    assert!(value_field(&empty,"currentSimTime").is_none());
    let full=wire::info(Some(planet),Some(&n),&sde).unwrap();
    let pins=wire::seq(value_field(&full,"pins").unwrap()).unwrap();
    assert_eq!(value_field(&pins[0],"schematicID").and_then(Value::as_int),Some(7));
    let visible=wire::public(&network::PublicPin{id:1,owner:2,type_id:1,point:Point::default(),is_cc:false,extracting:None},1);
    assert_eq!(value_field(&visible,"pinID").and_then(Value::as_int),Some(1));
    assert!(value_field(&visible,"contents").is_none());
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn guarded_surface_and_launch_history_rollback_together(){
    crate::tests::init_config();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture=crate::services::tests::fixture::create(&db).await.unwrap();
    let owner=fixture.character;
    let id=launch::next_id(&db).await.unwrap();
    let (sde,graph)=factory();
    let shared=std::sync::Arc::new(sde);
    let result:ResultOf<()>=db.transaction(move|tx,out:&mut Outbox|{
        let mut graph=graph.clone();
        let sde=shared.clone();
        Box::pin(async move{
            let mut state=surface::load_and_advance(tx,&sde,owner,id,0).await?;
            graph.planet=id;graph.owner=owner;
            graph.pins.insert(3,Pin{pin_id:3,type_id:2,active:true,last_run_time:Some(0),
                heads:BTreeMap::from([(0,Point::default())]),program:Some(Program{program_id:id,resource_type_id:3,cycle_time:FILETIME_HOUR,qty_per_cycle:100,install_time:0,expiry_time:FILETIME_DAY,head_radius:0.01}),..Default::default()});
            state.current=graph.clone();
            state.persist_delta(tx).await?;
            graph.revision=1;
            assert_eq!(network::load(tx,owner,id).await?,Some(graph.clone()));
            let mut state=surface::load_and_advance(tx,&sde,owner,id,0).await?;
            assert!(state.apply_spaceport_delta(1,&Goods::new(),&Goods::new()).is_err());
            assert!(state.apply_spaceport_delta(2,&Goods::from([(3,10)]),&Goods::from([(3,5)])).is_err());
            assert!(state.apply_spaceport_delta(2,&Goods::from([(4,2000)]),&Goods::new()).is_err());
            state.apply_spaceport_delta(2,&Goods::from([(4,2000)]),&Goods::from([(3,4)]))?;
            state.persist_delta(tx).await?;
            assert!(!save::delta(tx,&graph,&graph).await?);
            let mut latest=network::load(tx,owner,id).await?.unwrap();
            assert_eq!(latest.pins[&2].contents,Goods::from([(4,2000)]));
            latest.time=FILETIME_MINUTE;
            let launch=launch::Launch{launch_id:id,item_id:id,owner_id:owner,planet_id:id,solar_system_id:1,launch_time:1,expires_at:10,x:1.,y:2.,z:3.};
            launch::insert(tx,&launch).await?;
            assert!(save::abandon(tx,&latest).await?);
            assert!(network::load(tx,owner,id).await?.is_none());
            assert_eq!(network::segments(tx,id,3).await?[0].end_time,FILETIME_MINUTE);
            assert!(!launch::forget(tx,owner,id,9).await?);
            assert!(!launch::forget(tx,owner+1,id,10).await?);
            assert!(launch::by_item(tx,id).await?.is_some());
            notify_launches(out,owner);
            Err(denied())
        })
    },|(),_:Outbox|async move{panic!("rolled back publication")}).await;
    assert!(matches!(result,Err(CallError::User{..})));
    assert!(network::segments(&db,id,3).await.unwrap().is_empty());
    assert!(launch::by_id(&db,id).await.unwrap().is_none());
    crate::services::tests::fixture::cleanup(&db,fixture).await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE"]
async fn empty_colony_dispatch_checks_binding_and_authenticated_gm_role(){
    crate::tests::init_config();
    let db=crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let fixture=crate::services::tests::fixture::create(&db).await.unwrap();
    let (mut client,_peer)=crate::services::tests::client(db.clone(),fixture.character).await;
    let planet=client.sde.map.all_celestials().find_map(|c|wire::planet(&client.sde,c.item_id).ok()).unwrap();
    let binding=Value::Int(planet.id);
    let mut call=Call{request:None,service:"planetMgr",method:"GetPlanetInfo",bind_params:Some(&binding),bound:true,args:&[],kwargs:&Value::None};
    let info=dispatch(&mut client,&call).await.unwrap().unwrap();
    assert_eq!(value_field(&info,"solarSystemID").and_then(Value::as_int),Some(planet.system));
    assert!(value_field(&info,"pins").is_none());
    call.method="GetCommandPinsForPlanet";
    let wrong=[Value::Int(planet.id+1)];
    call.args=&wrong;
    assert!(matches!(dispatch(&mut client,&call).await,Some(Err(CallError::User{..}))));
    client.login.role=0;
    call.method="GMGetSynchedServerState";
    let owner=[Value::Int(fixture.character)];
    call.args=&owner;
    assert!(matches!(dispatch(&mut client,&call).await,Some(Err(CallError::User{..}))));
    client.login.role=ROLE_GML;
    call.method="GMAddCommodity";
    let add=[int(1),int(2),int(3)];
    call.args=&add;
    assert!(matches!(dispatch(&mut client,&call).await,Some(Err(CallError::User{..}))));
    call.method="GetPlanetsForChar";
    call.bound=false;
    call.bind_params=None;
    call.args=&[];
    assert!(matches!(dispatch(&mut client,&call).await,Some(Ok(Value::List(v))) if v.is_empty()));
    call.service="inventory";
    assert!(dispatch(&mut client,&call).await.is_none());
    crate::services::tests::fixture::cleanup(&db,fixture).await.unwrap();
}
