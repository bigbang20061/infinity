//! Integrate each head in FILETIME and combine equal footprints before
//! clipping. Reproject only the lost field, so empty history is exact.

use std::collections::BTreeMap;
use std::f64::consts::{LN_2, PI, TAU};
use std::sync::OnceLock;

use anyhow::{Result, ensure};
use infinity_core::consts::FILETIME_DAY;

use super::harmonics::{Modes, legendre, modes};
use super::{BANDS, COUNT, Policy, Spectrum};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Pressure {
    pub(crate) program_id: i64,
    pub(crate) head_id: i32,
    pub(crate) latitude: f64,
    pub(crate) longitude: f64,
    pub(crate) head_radius: f64,
    pub(crate) install_time: i64,
    pub(crate) end_time: i64,
}

impl Pressure {
    pub(super) fn strength(&self, p: &Policy, now: i64) -> Result<f64> {
        ensure!(self.install_time >= 0 && self.end_time >= self.install_time
            && (0.0..=PI).contains(&self.latitude) && self.longitude.is_finite()
            && (0.01..=0.05).contains(&self.head_radius), "invalid PI pressure segment");
        let stop = now.min(self.end_time);
        if stop <= self.install_time {
            return Ok(0.0);
        }
        let decay = LN_2 * 24.0 / p.half_life_hours;
        let run = (stop - self.install_time) as f64 / FILETIME_DAY as f64;
        let tail = (now - stop) as f64 / FILETIME_DAY as f64;
        // -expm1 preserves short runs even at modern FILETIME epochs.
        Ok(p.pressure_per_day * -(-decay * run).exp_m1() / decay * (-decay * tail).exp())
    }
}

struct Footprint {
    latitude: f64,
    longitude: f64,
    radius: f64,
    strength: f64,
}

fn footprints(p: &Policy, now: i64, rows: &[Pressure]) -> Result<Vec<Footprint>> {
    let mut ordered: Vec<_> = rows.iter().collect();
    ordered.sort_unstable_by_key(|row| (row.program_id, row.head_id));
    let mut previous = None;
    let mut merged = BTreeMap::new();
    for row in ordered {
        let id = (row.program_id, row.head_id);
        ensure!(previous != Some(id), "duplicate PI pressure segment");
        previous = Some(id);
        let strength = row.strength(p, now)?;
        if strength == 0.0 {
            continue;
        }
        let longitude = row.longitude.rem_euclid(TAU);
        let key = (row.latitude.to_bits(), longitude.to_bits(), row.head_radius.to_bits());
        merged.entry(key).or_insert(Footprint {
            latitude: row.latitude, longitude, radius: row.head_radius, strength: 0.0,
        }).strength += strength;
    }
    Ok(merged.into_values().collect())
}

/// Fixed midpoint grid. Nine sigma omits less than 3e-18 of a head's
/// peak; skip whole rings outside that cap and zero cells inside a ring.
pub(super) fn project(p: &Policy, now: i64, rows: &[Pressure], base: &Spectrum) -> Result<Spectrum> {
    let heads = footprints(p, now, rows)?;
    let mut loss = [0.0; COUNT];
    if heads.is_empty() {
        return Ok(loss);
    }
    let step = PI / p.pressure_rings as f64;
    static AZIMUTH: OnceLock<Vec<Modes>> = OnceLock::new();
    let azimuth = AZIMUTH.get_or_init(|| (0..2*p.pressure_rings)
        .map(|j| modes(j as f64 * step, BANDS)).collect());
    let mut ring = vec![0.0_f64; azimuth.len()];
    for i in 0..p.pressure_rings {
        let phi = (i as f64 + 0.5) * step;
        let (sin, cos) = phi.sin_cos();
        ring.fill(0.0);
        let mut active = false;
        for head in &heads {
            let cutoff = head.radius * p.pressure_cutoff_sigma;
            if (phi - head.latitude).abs() > cutoff {
                continue;
            }
            active = true;
            let (s, c) = head.latitude.sin_cos();
            let (sl, cl) = head.longitude.sin_cos();
            let limit = cutoff.cos();
            for (cell, m) in ring.iter_mut().zip(azimuth) {
                // Negative order stores sin(2pi - longitude).
                let dot = cos*c + sin*s*(cl*m[BANDS] - sl*m[BANDS-2]);
                if dot >= limit {
                    let distance = dot.min(1.0).acos() / head.radius;
                    *cell += head.strength * (-0.5 * distance * distance).exp();
                }
            }
        }
        if !active {
            continue;
        }
        let mut source = [0.0; 2*BANDS-1];
        legendre(phi, BANDS, |k, slot, y| source[slot] += base[k]*y);
        let mut lost = [0.0; 2*BANDS-1];
        for (&pressure, m) in ring.iter().zip(azimuth) {
            if pressure == 0.0 {
                continue;
            }
            let density = source.iter().zip(m).map(|(c,y)| c*y).sum::<f64>().max(0.0);
            let amount = density * pressure.min(p.max_pressure) * sin * step * step;
            for (sum, y) in lost.iter_mut().zip(m) {
                *sum += amount*y;
            }
        }
        legendre(phi, BANDS, |k, slot, y| loss[k] += lost[slot]*y);
    }
    Ok(loss)
}
