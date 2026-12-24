//! Pure main-bank apportionment regression; no database or physical ESS required.
use super::*;

#[test]
fn reduced_bank_awards_tied_cent_by_character_id_without_product_overflow() {
    let weight = 10_i128.pow(30);
    let bank = 2 * weight - 1;
    let contribution = IskAmount::from_cents(weight).unwrap();
    let allocations = allocate(IskAmount::from_cents(bank).unwrap(), vec![
        contributions::Row { character_id: 20, amount: contribution },
        contributions::Row { character_id: 10, amount: contribution },
    ]).unwrap();

    // The reduced bank makes equal fractional entitlements. Input order must
    // not decide who receives the indivisible remaining cent.
    assert_eq!(allocations, vec![
        (10, weight as u128, weight as u128),
        (20, (weight - 1) as u128, weight as u128),
    ]);
    assert_eq!(allocations.iter().map(|entry| entry.1).sum::<u128>(), bank as u128);
    assert!((bank as u128).checked_mul(weight as u128).is_none());
    assert_eq!(super::super::settlement::mul_div(bank as u128, weight as u128, (2 * weight) as u128).unwrap(),
        ((weight - 1) as u128, weight as u128));
}
