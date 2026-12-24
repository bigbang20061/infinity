//! Tower lifecycle, inventory and legacy consumer edge cases.
use super::*;
use std::collections::BTreeMap;
use infinity_service::values::value_field;

fn anchored()->Tower {
    Tower{item_id:100,type_id:12235,system_id:30000001,corp_id:98000001,alliance_id:None,
        moon_id:Some(40000001),position:[0.0;3],phase:"anchored".into(),started_ms:None,due_ms:None,
        generation:1,version:1,settings:serde_json::to_string(&Settings::default()).unwrap()}
}

#[test]
fn surface_distance_beats_center_and_id_breaks_ties(){
    let moons=[(3,[20.0,0.0,0.0],10.0),(1,[0.0,12.0,0.0],1.0),(2,[0.0,0.0,30.0],20.0)];
    let (id,point)=deployment::nearest([0.0;3],moons.into_iter(),10.0,100.0).unwrap();
    assert_eq!(id,2);
    assert_eq!(point,[0.0,0.0,-90.0]);
    assert!(deployment::nearest([0.0;3],moons.into_iter(),9.9,100.0).is_err());
    assert!(deployment::nearest([0.0;3],[(1,[0.0;3],3.0)].into_iter(),10.0,100.0).is_err());
}

#[test]
fn lease_survives_settings_but_not_a_new_transition(){
    let mut r=anchored();
    transition(&mut r,"onlining",Some(100),Some(200));
    let job=jobs::Deadline::of(&r);
    let mut settings=Settings::load(&r).unwrap();
    settings.notifications=false;
    r.settings=serde_json::to_string(&settings).unwrap();r.version+=1;
    assert!(job==jobs::Deadline::of(&r));
    let view=snapshot(&r).unwrap();
    assert_eq!((view.pos_state,view.pos_timestamp),(2,Some(filetime_from_unix_ms(100))));
    transition(&mut r,"anchored",None,None);
    transition(&mut r,"onlining",Some(100),Some(200));
    assert!(job!=jobs::Deadline::of(&r));
    transition(&mut r,"online",None,Some(300));
    let view=snapshot(&r).unwrap();
    assert_eq!((view.pos_state,view.pos_timestamp),(4,None));
    transition(&mut r,"unanchoring",Some(400),Some(500));
    let view=snapshot(&r).unwrap();
    assert_eq!(view.pos_state,0);
    assert!(!view.free);
}

#[test]
fn sovereignty_never_discounts_unclaimed_or_rounds_the_whole_batch(){
    for pair in [(None,None),(None,Some(4)),(Some(4),None),(Some(4),Some(3)),(Some(0),Some(0))]{
        assert_eq!(fuel::discount(pair.0,pair.1),1.0);
    }
    let factor=fuel::discount(Some(4),Some(4));
    assert_eq!(fuel::units(9,factor)*4,28);
    assert_eq!(fuel::units(1,factor)*4,4);
}

#[test]
fn catch_up_prepays_at_boundary_and_stops_at_first_unpaid_hour(){
    assert_eq!(fuel::timeline(100,100,10,1),(1,110,false));
    assert_eq!(fuel::timeline(100,109,10,0),(0,100,true));
    assert_eq!(fuel::timeline(100,119,10,2),(2,120,false));
    assert_eq!(fuel::timeline(100,120,10,2),(2,120,true));
    assert_eq!(fuel::timeline(100,500000000,10,2),(2,120,true));
}

#[test]
fn missing_charter_does_not_authorize_partial_burn_or_secondary_draw(){
    let stack=|item_id,type_id,quantity,flag_id|Item{item_id,type_id,quantity,flag_id,owner_id:98000001,location_id:100,
        singleton:false,group_id:0,category_id:0,custom_info:None,binding_owner:None};
    let items=[stack(1,4247,7,0),stack(2,4247,5,0),stack(3,24592,1,0),stack(4,24592,10,122)];
    let cost=BTreeMap::from([(4247,8),(24592,1)]);
    assert_eq!(fuel::plan(&items,&cost,1,0).unwrap(),vec![(0,0),(1,4),(2,0)]);
    assert!(fuel::plan(&items[..2],&cost,1,0).is_err());
    assert!(fuel::plan(&items,&BTreeMap::from([(24592,1)]),2,0).is_err());
    assert!(fuel::plan(&items,&cost,0,0).unwrap().is_empty());
}

#[test]
fn explicit_zero_does_not_mean_all_bays(){
    assert_eq!(bays::flag(Some(&Value::None)).unwrap(),None);
    assert_eq!(bays::flag(Some(&Value::Int(0))).unwrap(),Some(0));
    assert_eq!(bays::flag(Some(&Value::Int(122))).unwrap(),Some(122));
    assert!(bays::flag(Some(&Value::Int(172))).is_err());
    assert!(bays::flag(Some(&Value::Int(1<<32))).is_err());
}

#[test]
fn permissions_roundtrip_rejects_foreign_rows_and_sentry_has_owner_line(){
    let settings=Settings::default();
    let permissions=settings.permissions(&[]);
    let [flags,usage]=permissions.items().unwrap() else {panic!("missing permissions pair")};
    let header=value_field(usage,"header").unwrap().items().unwrap();
    assert_eq!(header[0].as_text().as_deref(),Some("structureID"));
    assert_eq!(pos_mgr::permissions(flags,usage).unwrap(),([0;4],BTreeMap::new()));
    assert!(pos_mgr::permissions(flags,&Value::list([Value::tuple([Value::Int(101)])])).is_err());
    let r=anchored();
    let row=settings.sentry(&r);
    let line=value_field(&row,"line").unwrap().items().unwrap();
    assert_eq!(line[4].as_int(),Some(r.corp_id));
    assert!(matches!(line[0],Value::None));
}
