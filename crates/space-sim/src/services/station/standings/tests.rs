use super::*;
#[test]
fn standing_rounding_matches_python_two_binary_float_cases() {
    for (value, expected) in [(2.675, 2.67), (2.985, 2.98), (2.995, 3.0), (3.005, 3.0), (-0.055, -0.06), (-0.045, -0.04), (2.625, 2.63), (-2.625, -2.63)] {
        assert_eq!(rounded_standing(value), expected, "{value}");
    }
    assert_eq!(rounded_standing(0.0).to_bits(), 0.0_f64.to_bits());
    assert_eq!(rounded_standing(-0.0).to_bits(), (-0.0_f64).to_bits());
    assert_eq!(rounded_standing(-f64::MIN_POSITIVE).to_bits(), (-0.0_f64).to_bits());
    assert!(rounded_standing(f64::NAN).is_nan());
    assert_eq!(rounded_standing(f64::MAX), f64::MAX);
}
