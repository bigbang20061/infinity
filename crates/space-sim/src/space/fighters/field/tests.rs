//! An explicit grant cannot override hostile-source restrictions.
use super::*;

#[test]
fn missing_field_flag_allows_mobility_only() {
    for effect in [EFFECT_EXCLUDED_6440, EFFECT_EXCLUDED_6441, EFFECT_EXCLUDED_6439, EFFECT_EXCLUDED_6442] {
        assert!(permits_inside(effect, None));
        assert!(permits_inside(effect, Some(true)));
        assert!(!permits_inside(effect, Some(false)));
    }
    for effect in [EFFECT_EXCLUDED_6465, EFFECT_EXCLUDED_6431, EFFECT_EXCLUDED_6437,
        EFFECT_EXCLUDED_6485, EFFECT_EXCLUDED_6554] {
        for flag in [None, Some(false), Some(true)] {
            assert!(!permits_inside(effect, flag));
        }
    }
}
