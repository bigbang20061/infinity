//! Server-authored PI resource fields. The headerless f32 SH layout is a
//! reference-compatible candidate, not verified against the native renderer.
//! Only pressure segments persist. Rebuilding a scan cannot change installed Q.

mod harmonics;
mod pressure;

use std::f64::consts::{PI, TAU};

use anyhow::{Result, ensure};
use sha2::{Digest, Sha256};

use crate::lua::content::planetary::{BANDS, Policy, policy};
use harmonics::{COUNT, Spectrum, basis};
pub(crate) use pressure::Pressure;

#[derive(Debug)]
pub(crate) struct Field {
    current: [f32; COUNT],
    base: [f32; COUNT],
}

impl Field {
    pub(crate) fn quality(&self) -> f64 {
        f64::from(self.current[0]) / (4.0 * PI).sqrt()
    }

    pub(crate) fn sample(&self, latitude: f64, longitude: f64) -> f64 {
        self.sample_bands(latitude, longitude, BANDS)
    }

    pub(crate) fn sample_bands(&self, latitude: f64, longitude: f64, bands: usize) -> f64 {
        if !(1..=BANDS).contains(&bands) || !(0.0..=PI).contains(&latitude) || !longitude.is_finite() {
            return 0.0;
        }
        let values = basis(latitude, longitude.rem_euclid(TAU), bands);
        self.current[..bands * bands].iter().zip(values.iter())
            .map(|(&c, y)| f64::from(c) * y).sum::<f64>().max(0.0)
    }

    pub(crate) fn bytes(&self, bands: usize) -> Result<Vec<u8>> {
        self.encode(bands, false)
    }

    pub(crate) fn depletion_bytes(&self, bands: usize) -> Result<Vec<u8>> {
        self.encode(bands, true)
    }

    fn encode(&self, bands: usize, loss: bool) -> Result<Vec<u8>> {
        ensure!((1..=BANDS).contains(&bands), "invalid PI scan bands");
        let mut data = Vec::with_capacity(4 * bands * bands);
        for i in 0..bands * bands {
            let c = if loss { self.base[i] - self.current[i] } else { self.current[i] };
            data.extend_from_slice(&c.to_le_bytes());
        }
        Ok(data)
    }
}

/// Rows must include all owners for exactly this planet/resource pair.
pub(crate) fn generate(planet_id: i64, resource_type_id: i32, now: i64, rows: &[Pressure]) -> Result<Field> {
    ensure!(planet_id > 0 && resource_type_id > 0 && now >= 0, "invalid PI field key or time");
    let p = policy().map_err(|error| anyhow::anyhow!("planetary policy: {error}"))?;
    let base = distribution(p, planet_id, resource_type_id);
    let loss = pressure::project(p, now, rows, &base)?;
    let field = Field {
        current: std::array::from_fn(|i| (base[i] - loss[i]) as f32),
        base: base.map(|c| c as f32),
    };
    ensure!(field.current.iter().chain(&field.base).all(|v| v.is_finite()), "invalid PI projection");
    Ok(field)
}

fn distribution(p: &Policy, planet: i64, resource: i32) -> Spectrum {
    let seed = Sha256::new().chain_update(p.seed_domain.as_bytes())
        .chain_update(planet.to_le_bytes()).chain_update(resource.to_le_bytes());
    let mut index = 0_u32;
    let mut draw = |[min, max]: [f64; 2]| {
        let digest = seed.clone().chain_update(index.to_le_bytes()).finalize();
        index += 1;
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&digest[..8]);
        let unit = (u64::from_le_bytes(bytes) >> 11) as f64 / (1_u64 << 53) as f64;
        min + (max - min) * unit
    };
    let mean = draw(p.mean);
    let mut result = [0.0; COUNT];
    for _ in 0..p.hotspots {
        let center = basis(draw([-1.0, 1.0]).acos(), draw([0.0, TAU]), BANDS);
        let moments = harmonics::gaussian_moments(draw(p.width), p.radial_samples);
        for (l, moment) in moments.iter().enumerate() {
            for i in l*l..(l+1)*(l+1) {
                result[i] += center[i] * moment;
            }
        }
    }
    let scale = mean * (4.0 * PI).sqrt() / result[0];
    result.map(|c| c * scale)
}

#[cfg(all(test, feature = "tests-services"))]
mod tests;
