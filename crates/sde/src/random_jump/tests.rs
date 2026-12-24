//! Synthetic parser and extraction geometry regression, not live SDE evidence.
//! Exercises the `randomJump` former-neighbour centroid policy through the real
//! parser; runtime/native input verification belongs to the runtime test lane.
use super::*;

#[test]
fn authored_pools_extract_from_anchor_centroid_inclusive_and_enabled() {
    let (json, map, types, lists) = testing::fixture(false);
    let pools = Pools::from_json(&json, &map, &types, &lists).unwrap();
    // The moved origin is 100 LY away on each axis. Neither anchor alone is
    // within 2.5 LY of the boundary point; their centroid is exactly 2.5 LY away.
    assert_eq!(pools.extraction(30_000_001), Some([30_001_001, 30_001_002, 30_001_101].as_slice()));
    assert_eq!(pools.pool(INTERNAL).unwrap().len(), 18);
    assert!(!pools.pool(INTERNAL).unwrap().contains(&30_000_001));
    assert!(!pools.pool(INTERNAL).unwrap().contains(&30_000_002));

    let (json, map, types, lists) = testing::fixture(true);
    let pools = Pools::from_json(&json, &map, &types, &lists).unwrap();
    assert_eq!(pools.extraction(30_000_001), Some([30_001_001, 30_001_002].as_slice()));
}
