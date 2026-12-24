use super::*;
use crate::space::starbases::tests::control::charge;

#[test]
fn delayed_snapshot_ack_retains_the_later_debit(){
    crate::tests::init_config();
    let mut s=System::default();
    let item=charge();
    let id=item.item_id;
    s.starbases.control.dirty.insert(id,QuantityChange::new(&item,Some(2)));
    let first=s.battery_debits(None);
    assert!(s.battery_debits(Some(502)).is_empty());
    s.starbases.control.dirty.get_mut(&id).unwrap().quantity=None;
    s.ack_battery_debits(&first);
    s.ack_battery_debits(&first);
    let second=s.battery_debits(Some(501));
    assert_eq!((second[&id].expected_quantity,second[&id].quantity),(2,None));
    s.ack_battery_debits(&second);
    assert!(s.battery_debits(None).is_empty());
}
