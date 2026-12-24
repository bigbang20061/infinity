//! Distance boundaries for orbital cargo access.
use super::*;
#[test]
fn strict_surface_distance(){
    assert!(within(customs::POCO,2499.99));
    assert!(!within(customs::INTERBUS,2500.));
    assert!(within(GANTRY,2999.99));
    assert!(!within(GANTRY,3000.));
}

