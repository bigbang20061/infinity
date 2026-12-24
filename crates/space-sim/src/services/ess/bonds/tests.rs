//! Exact denomination and cargo-slot regressions for ESS bond settlements.
use super::*;

#[test]
fn greedy_bonds_preserve_sub_denomination_remainder() {
    // 11,110,000.99 ISK: one of each denomination, never a wallet credit.
    let budget = 1_111_000_099;
    let (quantities, issued) = plan(budget, 4);
    assert_eq!(quantities, [1, 1, 1, 1]);
    assert_eq!(issued, 1_111_000_000);
    assert_eq!(budget - issued, 99);
    assert_eq!(plan(999_999, 100), ([0; 4], 0));
}

#[test]
fn full_cargo_limits_face_value_without_consuming_unissued_balance() {
    let budget = 1_111_000_099;
    let (quantities, issued) = plan(budget, 2);
    assert_eq!(quantities, [1, 1, 0, 0]);
    assert_eq!(issued, 1_100_000_000);
    assert_eq!(quantities.iter().sum::<i64>(), 2);
    assert_eq!(budget - issued, 11_000_099);
    assert_eq!(plan(budget, 0), ([0; 4], 0));
}
