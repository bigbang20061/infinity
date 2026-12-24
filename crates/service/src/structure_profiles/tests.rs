//! Exact settings and independent group grants for structure consumers.
use super::{AccessRequest, AccessSubject, Decision::{Allowed, Denied}, SettingValue::*, evaluation, spec};
use crate::access_groups::{ADMIN, EXCLUDED, MEMBER, PUBLIC};
use infinity_storage::dao::{access_groups::Member, structures::profiles::evaluation::Match};

#[test]
fn exact_wire_and_storage_limits() {
    for (id, wire, expected) in [
        (3, 50.0, PercentBasisPoints(5000)), (4, 11.5, PercentBasisPoints(1150)),
        (26, 2.75, PercentBasisPoints(275)), (33, 0.29, PercentBasisPoints(29)),
        (20, 1e9, WholeUnits(1_000_000_000)), (23, 1e8, WholeUnits(100_000_000)),
        (34, 2000.0, WholeUnits(2000)), (4, 0.0, PercentBasisPoints(0)),
    ] {
        assert_eq!(spec::from_wire(id, wire).unwrap(), Some(expected));
        assert_eq!(spec::from_storage(id, Some(&expected.to_storage())).unwrap(), Some(expected));
        assert_eq!(expected.to_wire(), wire);
    }
    for id in [17, 19, 35, 36] {
        assert_eq!(spec::from_wire(id, 0.0).unwrap(), None);
        assert!(spec::from_storage(id, Some("0")).is_err());
        assert!(spec::from_wire(id, 1.0).is_err());
    }
    for (id, bad) in [(0, 0.0), (24, 0.0), (4, 11.6), (3, 0.01), (32, 0.001),
        (29, 10.01), (34, 2001.0), (20, 1.1), (23, -1.0), (26, f64::NAN), (4, f64::INFINITY)] {
        assert!(spec::from_wire(id, bad).is_err());
    }
}

#[test]
fn independent_grants_preserve_order_scope_and_free_rates() {
    let corp = 98_000_001;
    let mut subject = AccessSubject { character_id: 101, corporation_id: corp, alliance_id: Some(202),
        is_live_player_corp: true, is_effective_director: true };
    let row = |group_id, setting_id, value: Option<&str>, member: Option<(i64, i32)>| Match {
        group_id, setting_id, value: value.map(String::from), owner_corp_id: corp, profile_id: 7,
        creator_id: if group_id == 4 { corp } else { 303 },
        member: member.map(|(member_id, membership_type)| Member { member_id, membership_type }),
    };
    let rows = [
        row(1, 4, Some("0"), Some((101, ADMIN))), row(1, 4, Some("0"), Some((202, EXCLUDED))),
        row(2, 4, Some("5"), Some((101, MEMBER))), row(3, 4, Some("2"), Some((PUBLIC, MEMBER))),
        row(3, 26, Some("0"), Some((PUBLIC, MEMBER))), row(4, 19, None, None),
    ];
    let request = |owner_corp_id, setting_id| AccessRequest { structure_id: 1, owner_corp_id, profile_id: 7, setting_id };
    let requests = [request(corp, 19), request(corp, 4), request(corp, 17), request(corp + 1, 4),
        request(corp, 26), request(corp, 4)];
    let market = Allowed { value: Some(PercentBasisPoints(200)) };
    assert_eq!(evaluation::decisions(&subject, &requests, &rows).unwrap(),
        [Allowed { value: None }, market, Denied, Denied, Allowed { value: Some(PercentBasisPoints(0)) }, market]);
    subject.is_live_player_corp = false;
    assert_eq!(evaluation::decisions(&subject, &requests[..1], &rows).unwrap(), [Denied]);
}
