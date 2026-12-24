use super::*;
#[test]
fn transition_policy_rejects_invalid_duration_and_standing() {
    let mut config = FacwarConfig::default();
    assert!(config.validate().is_ok());
    config.transition_seconds = i64::MAX;
    assert!(config.validate().is_err());
    config.transition_seconds = 1;
    config.minimum_member_standing = f64::NAN;
    assert!(config.validate().is_err());
}
