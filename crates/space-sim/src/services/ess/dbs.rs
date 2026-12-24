//! Pure daily DBS advancement for pre-DBS settled base bounty pressure.
//! Mirrors dynamicBountyMgr output using game.ess_systems and configured server
//! policy, not a claimed retail equation. The first overdue day consumes pressure;
//! remaining overdue days recover toward equilibrium in O(1). No PvP-loss input.

use infinity_config::ess::EssConfig;
use infinity_core::{isk::{AmountError, IskAmount}, time::filetime_ticks_from_seconds};
use infinity_service::call::CallError;
use infinity_storage::dao::ess::systems::Row;

pub(super) fn advance(row: &mut Row, now: i64, cfg: &EssConfig) -> Result<bool, CallError> {
    if now < row.next_dbs_at { return Ok(false); }
    let interval = filetime_ticks_from_seconds(cfg.time_interval_seconds);
    let elapsed = (now - row.next_dbs_at) / interval + 1;
    let mut idle_periods = elapsed;
    let mut output = row.dbs_output_ppm;
    if row.period_bounty_cents > 0 {
        let target = IskAmount::from_whole_isk(i128::from(cfg.target_daily_bounty_isk)).ok_or(AmountError)?.cents() as u128;
        let pressure = (row.period_bounty_cents as u128).min(target);
        let delta = super::settlement::mul_div(pressure, cfg.max_step_down_ppm as u128, target)?.0;
        output = (i128::from(output) - delta as i128).clamp(i128::from(cfg.min_output_ppm), i128::from(cfg.max_output_ppm)) as i64;
        idle_periods -= 1;
    }
    let distance = (i128::from(output) - i128::from(cfg.equilibrium_ppm)).abs();
    let recovery = (i128::from(idle_periods) * i128::from(cfg.idle_step_ppm)).min(distance);
    output = if output < cfg.equilibrium_ppm {
        (i128::from(output) + recovery) as i64
    } else { (i128::from(output) - recovery) as i64 };
    row.dbs_output_ppm = output.clamp(cfg.min_output_ppm, cfg.max_output_ppm);
    row.period_bounty_cents = 0;
    row.dbs_period_id = row.dbs_period_id.checked_add(elapsed).ok_or(AmountError)?;
    row.dbs_period_started_at = row.next_dbs_at.checked_add((elapsed - 1).checked_mul(interval).ok_or(AmountError)?).ok_or(AmountError)?;
    row.next_dbs_at = row.dbs_period_started_at.checked_add(interval).ok_or(AmountError)?;
    Ok(true)
}
