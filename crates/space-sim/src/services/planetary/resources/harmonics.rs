//! Real orthonormal basis, positive diagonal phase. Split longitude from
//! colatitude so a pressure ring only needs one Legendre recurrence.

use std::f64::consts::{PI, SQRT_2, TAU};
use super::BANDS;

pub(super) const COUNT: usize = BANDS * BANDS;
pub(super) type Spectrum = [f64; COUNT];
pub(super) type Modes = [f64; 2 * BANDS - 1];

pub(super) fn modes(longitude: f64, bands: usize) -> Modes {
    let mut out = [0.0; 2 * BANDS - 1];
    out[BANDS - 1] = 1.0;
    for m in 1..bands {
        let (sin, cos) = ((TAU - longitude) * m as f64).sin_cos();
        out[BANDS - 1 - m] = sin;
        out[BANDS - 1 + m] = cos;
    }
    out
}

/// For each signed order return the wire index, Fourier slot, and normalized
/// associated Legendre value (without the longitude multiplier).
pub(super) fn legendre(phi: f64, bands: usize, mut emit: impl FnMut(usize, usize, f64)) {
    let (sin, x) = phi.sin_cos();
    let mut diagonal = 1.0 / (4.0 * PI).sqrt();
    for m in 0..bands {
        let order = m as f64;
        if m > 0 {
            diagonal *= sin * ((2.0 * order + 1.0) / (2.0 * order)).sqrt();
        }
        let mut previous = 0.0;
        let mut value = if m == 0 { diagonal } else { diagonal * SQRT_2 };
        for l in m..bands {
            let center = l*l + l;
            emit(center + m, BANDS - 1 + m, value);
            if m != 0 {
                emit(center - m, BANDS - 1 - m, value);
            }
            let n = (l + 1) as f64;
            let denom = n*n - order*order;
            let a = ((4.0*n*n - 1.0) / denom).sqrt();
            let b = if l == m { 0.0 } else {
                ((2.0*n + 1.0) * ((n-1.0).powi(2) - order*order) / ((2.0*n - 3.0) * denom)).sqrt()
            };
            (previous, value) = (value, a*x*value - b*previous);
        }
    }
}

pub(super) fn basis(phi: f64, longitude: f64, bands: usize) -> Spectrum {
    let azimuth = modes(longitude, bands);
    let mut out = [0.0; COUNT];
    legendre(phi, bands, |i, slot, value| out[i] = value * azimuth[slot]);
    out
}

/// Funk-Hecke: a radial hotspot projects as Y_lm(center) times one
/// Legendre integral per degree. The common Simpson factor cancels when
/// scaling the combined distribution to its target mean.
pub(super) fn gaussian_moments(width: f64, steps: usize) -> [f64; BANDS] {
    let mut sums = [0.0; BANDS];
    for i in 1..steps {
        let angle = PI * i as f64 / steps as f64;
        let (sin, x) = angle.sin_cos();
        let weight = if i % 2 == 0 { 2.0 } else { 4.0 };
        let mut value = weight * sin * (-0.5 * (angle / width).powi(2)).exp();
        let mut previous = 0.0;
        for (l, sum) in sums.iter_mut().enumerate() {
            *sum += value;
            let degree = l as f64;
            let next = ((2.0 * degree + 1.0) * x * value - degree * previous) / (degree + 1.0);
            (previous, value) = (value, next);
        }
    }
    sums
}
