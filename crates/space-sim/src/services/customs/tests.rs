//! Settings accepted by orbitalConfiguration.py. Exercise the real KeyVal
//! decoder without a database; mutation and timers are covered by jobs tests.
use super::*;
use crate::services::skyhooks::planet_orbital_registry_broker::encode;
use infinity_storage::dao::skyhooks::SettingsRow;

#[test]
fn nullable_bands_remain_distinct_from_free_and_no_acl_is_accepted(){
    let mut settings=SettingsRow {item_id:1,reinforce_hour:23,tax_rates:[None,Some(0.0),Some(1.0),None,None,None,None],
        standing:-5.0,allow_alliance:true,allow_standings:false,take_acl:None};
    let input=|s:&SettingsRow|{
        let Value::Tuple(mut args)=encode(s) else {panic!("not a settings tuple")};
        args.insert(0,Value::Int(s.item_id));
        planet_orbital_registry_broker::decode(&args)
    };
    assert_eq!(input(&settings).unwrap().rates,settings.tax_rates);
    settings.take_acl=Some(123);
    assert!(input(&settings).is_err());
    settings.take_acl=None;
    settings.reinforce_hour=24;
    assert!(input(&settings).is_err());
    settings.reinforce_hour=0;
    for rate in [-0.01,1.01,f64::INFINITY,f64::NAN]{
        settings.tax_rates[0]=Some(rate);
        assert!(input(&settings).is_err());
    }
}
