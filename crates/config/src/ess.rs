//! Operator-owned ESS balance and clock policy; no retail equation is claimed.
//! Mirrors settings consumed by `dynamicresources/client/ess/settings.py` and
//! `dynamicResourceSvc.py`. Root TOML supplies overrides; no static or game tables
//! are read here. PvP ship-loss inputs are not part of the DBS policy.

use anyhow::{Result, ensure};
use serde::Deserialize;

/// Server policy basis-point denominator, shared by splitting and wire settings.
pub const BASIS_POINTS: i64 = 10_000;
/// Server policy fixed-point output denominator; one million represents 1.0x.
pub const OUTPUT_SCALE: i64 = 1_000_000;
/// Client reserve access counts are displayed in minutes, requiring this pulse cadence.
const RESERVE_PULSE_SECONDS: i64 = 60;

#[derive(Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EssConfig {
    /// Server policy minimum DBS multiplier in ppm; default 1.0x.
    pub min_output_ppm: i64,
    /// Server policy maximum DBS multiplier in ppm; default 2.0x.
    pub max_output_ppm: i64,
    /// Server policy idle equilibrium in ppm; default 1.5x.
    pub equilibrium_ppm: i64,
    /// Server policy DBS settlement period; default one day.
    pub time_interval_seconds: i64,
    /// Server policy maximum pressure depletion per period; default 0.10x.
    pub max_step_down_ppm: i64,
    /// Server policy idle recovery per period; default 0.05x.
    pub idle_step_ppm: i64,
    /// Server policy pre-DBS bounty reaching maximum depletion; default one billion ISK.
    pub target_daily_bounty_isk: i64,
    /// Server policy immediate gross share; default 60%.
    pub direct_basis_points: i64,
    /// Server policy main-bank share; default 39%, including rounding remainder.
    pub main_basis_points: i64,
    /// Server policy reserve-bank share; default 1%.
    pub reserve_basis_points: i64,
    /// Server policy share of stolen main-bank funds issued as bonds; default 80%.
    pub main_theft_payout_basis_points: i64,
    /// Server policy main-bank payment period; default 9900 seconds.
    pub autopayment_interval_seconds: i64,
    /// Server policy late payment window; default 360 seconds.
    pub buffer_time_seconds: i64,
    /// Server policy reserve pulse period; default 60 seconds.
    pub reserve_pulse_interval_seconds: i64,
    /// Server policy reserve payout curve ceiling; default fifteen million ISK.
    pub reserve_bank_max_payout_isk: i64,
    /// Server policy reserve access time factor; default 1.5.
    pub reserve_bank_time_access_factor: f64,
    /// Server policy reserve curve window factor; default 1.5.
    pub reserve_window_access_factor: f64,
    /// Server policy rising curve exponent; default 2.0.
    pub reserve_payout_exponent_lead: f64,
    /// Server policy falling curve exponent; default 2.0.
    pub reserve_payout_exponent_tail: f64,
    /// Server policy reserve curve padding; default zero.
    pub reserve_payout_padding_value: f64,
    /// Server policy early window threshold; default two thirds.
    pub early_payout_threshold_factor: f64,
    /// Server policy late window threshold; default one third.
    pub late_payout_threshold_factor: f64,
}

impl Default for EssConfig {
    fn default() -> Self {
        Self {
            min_output_ppm: 1_000_000, max_output_ppm: 2_000_000,
            equilibrium_ppm: 1_500_000, time_interval_seconds: 86_400,
            max_step_down_ppm: 100_000, idle_step_ppm: 50_000,
            target_daily_bounty_isk: 1_000_000_000,
            direct_basis_points: 6000, main_basis_points: 3900, reserve_basis_points: 100,
            main_theft_payout_basis_points: 8000,
            autopayment_interval_seconds: 9900, buffer_time_seconds: 360,
            reserve_pulse_interval_seconds: RESERVE_PULSE_SECONDS, reserve_bank_max_payout_isk: 15_000_000,
            reserve_bank_time_access_factor: 1.5, reserve_window_access_factor: 1.5,
            reserve_payout_exponent_lead: 2.0, reserve_payout_exponent_tail: 2.0,
            reserve_payout_padding_value: 0.0,
            early_payout_threshold_factor: 2.0 / 3.0,
            late_payout_threshold_factor: 1.0 / 3.0,
        }
    }
}

impl EssConfig {
    pub fn validate(&self) -> Result<()> {
        ensure!(self.min_output_ppm > 0 && self.max_output_ppm > self.min_output_ppm,
            "ess output bounds must be positive and strictly increasing");
        ensure!((self.min_output_ppm..=self.max_output_ppm).contains(&self.equilibrium_ppm),
            "ess.equilibrium_ppm must be inside the output bounds");
        ensure!(self.max_step_down_ppm > 0 && self.idle_step_ppm > 0,
            "ess DBS steps must be positive");
        ensure!(self.target_daily_bounty_isk > 0 && self.reserve_bank_max_payout_isk > 0,
            "ess bounty target and reserve payout must be positive");
        let shares = [self.direct_basis_points, self.main_basis_points, self.reserve_basis_points];
        ensure!(shares.iter().all(|share| (0..=BASIS_POINTS).contains(share))
            && shares.iter().sum::<i64>() == BASIS_POINTS && self.main_basis_points > 0,
            "ess shares must sum to 10000 with a positive main-bank share");
        ensure!((1..=BASIS_POINTS).contains(&self.main_theft_payout_basis_points),
            "ess.main_theft_payout_basis_points must be between 1 and 10000");
        ensure!(self.reserve_pulse_interval_seconds == RESERVE_PULSE_SECONDS,
            "ess.reserve_pulse_interval_seconds must be 60 for client access windows");
        for (name, value) in [
            ("ess.time_interval_seconds", self.time_interval_seconds),
            ("ess.autopayment_interval_seconds", self.autopayment_interval_seconds),
            ("ess.buffer_time_seconds", self.buffer_time_seconds),
            ("ess.reserve_pulse_interval_seconds", self.reserve_pulse_interval_seconds),
        ] {
            ensure!(value > 0, "{name} must be positive");
            super::game::duration(name, value, infinity_core::consts::FILETIME_SECOND, true)?;
        }
        ensure!(self.buffer_time_seconds < self.autopayment_interval_seconds,
            "ess.buffer_time_seconds must be shorter than the payment period");
        for value in [self.reserve_bank_time_access_factor, self.reserve_window_access_factor,
            self.reserve_payout_exponent_lead, self.reserve_payout_exponent_tail] {
            ensure!(value.is_finite() && value > 0.0, "ess reserve curve factors must be finite and positive");
        }
        ensure!(self.reserve_payout_padding_value.is_finite() && self.reserve_payout_padding_value >= 0.0,
            "ess reserve padding must be finite and nonnegative");
        ensure!(self.late_payout_threshold_factor.is_finite()
            && self.early_payout_threshold_factor.is_finite()
            && self.late_payout_threshold_factor > 0.0
            && self.late_payout_threshold_factor < self.early_payout_threshold_factor
            && self.early_payout_threshold_factor < 1.0,
            "ess reserve thresholds must satisfy 0 < late < early < 1");
        Ok(())
    }
}
