//! Wire, quotation and pressure boundaries for planetary-v1.

use infinity_core::consts::FILETIME_DAY as DAY;

use super::*;

const HEAD: Pressure = Pressure {
    program_id: 1,
    head_id: 0,
    latitude: PI / 2.0,
    longitude: PI / 2.0,
    head_radius: 0.05,
    install_time: DAY,
    end_time: 3 * DAY,
};

#[test]
fn scan_prefix_and_quote_share_little_endian_coefficients() {
    let field = generate(42, 2267, 0, &[]).unwrap();
    let full = field.bytes(30).unwrap();
    assert_eq!(full.len(), 3600);
    for bands in 1..=30 {
        let bytes = field.bytes(bands).unwrap();
        assert_eq!(bytes, &full[..4 * bands * bands]);
        let y = basis(1.2, 0.7, bands);
        let decoded = bytes.chunks_exact(4).zip(y).map(|(raw, weight)| {
            let coefficient = f32::from_le_bytes(raw.try_into().unwrap());
            assert!(coefficient.is_finite());
            f64::from(coefficient) * weight
        }).sum::<f64>();
        assert_eq!(field.sample_bands(1.2, 0.7, bands), decoded.max(0.0));
    }
    assert!(field.bytes(0).is_err());
    assert!(field.bytes(31).is_err());
    assert!(field.depletion_bytes(usize::MAX).is_err());
    assert_eq!(field.sample(1.2, 0.0), field.sample(1.2, TAU));
    assert_eq!(field.sample(f64::NAN, 0.0), 0.0);
    assert!((field.sample_bands(0.0, 0.0, 1) - field.quality()).abs() < 1e-12);
}

#[test]
fn signed_orders_and_addition_theorem_hold_through_degree_29() {
    let equator = basis(PI / 2.0, PI / 2.0, BANDS);
    let dipole = (3.0 / (4.0 * PI)).sqrt();
    assert!((equator[1] + dipole).abs() < 1e-14);
    assert!((basis(0.0, 0.0, 2)[2] - dipole).abs() < 1e-14);
    assert!((basis(PI / 2.0, 0.0, 2)[3] - dipole).abs() < 1e-14);
    for phi in [0.0, 0.72, PI / 2.0, PI] {
        let y = basis(phi, 2.1, BANDS);
        for l in 0..BANDS {
            let norm: f64 = y[l*l..(l+1)*(l+1)].iter().map(|v| v*v).sum();
            assert!((norm * 4.0 * PI - (2*l+1) as f64).abs() < 1e-10);
        }
    }
}

#[test]
fn seed_is_scoped_to_planet_and_resource_not_read_time() {
    let original = generate(42, 2267, 0, &[]).unwrap();
    assert!((40.0..=120.0).contains(&original.quality()));
    assert_eq!(original.current, generate(42, 2267, DAY, &[HEAD]).unwrap().current);
    assert_ne!(original.current, generate(43, 2267, 0, &[]).unwrap().current);
    assert_ne!(original.current, generate(42, 2268, 0, &[]).unwrap().current);
    assert_eq!(original.depletion_bytes(30).unwrap(), vec![0; 3600]);
}

#[test]
fn injection_stops_at_actual_end_and_recovery_survives_splitting() {
    let p = policy().unwrap();
    assert_eq!(HEAD.strength(p, 0).unwrap(), 0.0);
    assert_eq!(HEAD.strength(p, DAY).unwrap(), 0.0);
    assert!((HEAD.strength(p, DAY + 1).unwrap() - 0.08 / DAY as f64).abs() < 1e-24);
    let peak = HEAD.strength(p, 3 * DAY).unwrap();
    assert!((peak - 0.08 / std::f64::consts::LN_2).abs() < 1e-14);
    assert!((HEAD.strength(p, 5 * DAY).unwrap() - peak / 2.0).abs() < 1e-14);
    let first = Pressure { end_time: 2 * DAY, ..HEAD };
    let second = Pressure { install_time: 2 * DAY, program_id: 2, ..HEAD };
    for t in [DAY, 2 * DAY, 3 * DAY, 5 * DAY] {
        let split = first.strength(p, t).unwrap() + second.strength(p, t).unwrap();
        assert!((split - HEAD.strength(p, t).unwrap()).abs() < 1e-14);
    }
}

#[test]
fn overlapping_programs_clip_before_projection_and_recover() {
    let p = policy().unwrap();
    let mut uniform = [0.0; COUNT];
    uniform[0] = (4.0 * PI).sqrt();
    let mut rows: Vec<_> = (1..=20).map(|program_id| Pressure { program_id, ..HEAD }).collect();
    let single = pressure::project(p, 3 * DAY, &[HEAD], &uniform).unwrap();
    let combined = pressure::project(p, 3 * DAY, &rows, &uniform).unwrap();
    assert!(single[0] > 0.0 && combined[0] > single[0]);
    assert!(combined[0] < 20.0 * single[0]);
    assert!(combined[1] < 0.0);
    rows.reverse();
    assert_eq!(combined, pressure::project(p, 3 * DAY, &rows, &uniform).unwrap());
    let recovered = pressure::project(p, 5 * DAY, &[HEAD], &uniform).unwrap();
    assert!((recovered[0] - single[0] / 2.0).abs() < 1e-14);
}

#[test]
fn malformed_history_cannot_poison_a_scan() {
    let p = policy().unwrap();
    for invalid in [
        Pressure { latitude: f64::NAN, ..HEAD },
        Pressure { longitude: f64::INFINITY, ..HEAD },
        Pressure { head_radius: 0.0, ..HEAD },
        Pressure { end_time: DAY - 1, ..HEAD },
    ] {
        assert!(invalid.strength(p, 3 * DAY).is_err());
    }
    assert!(generate(42, 2267, 3 * DAY, &[HEAD, HEAD]).is_err());
}
