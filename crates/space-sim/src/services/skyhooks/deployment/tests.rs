//! Replacement admission must not interrupt the old deadline or confer rights
//! by alliance. Cargo, physical publication and rollback use the Hub fixture.
use super::{customs::*, eligible};

#[test]
fn only_own_idle_whitelisted_orbitals_are_candidates() {
    let allowed = [POCO, GANTRY];
    let office = Office {
        item_id: 1, planet_id: 2, system_id: 3, owner_id: 4, type_id: POCO,
        state: ANCHORED, due: None, generation: 8, updated_at: 9,
        x: 1.0, y: 2.0, z: 3.0,
    };
    for type_id in allowed {
        let row = Office { type_id, ..office };
        assert!(eligible(&row, row.owner_id, &allowed));
        assert!(!eligible(&row, row.owner_id + 1, &allowed));
        assert!(!eligible(&row, row.owner_id, &[]));
        assert!(!eligible(&Office { due: Some(10), ..row }, row.owner_id, &allowed));
        for state in [FREE, ANCHORING, UNANCHORING, UPGRADING, REINFORCED] {
            assert!(!eligible(&Office { state, ..row }, row.owner_id, &allowed));
        }
    }
    assert!(!eligible(&Office { type_id: INTERBUS, ..office }, office.owner_id, &[INTERBUS]));
}
