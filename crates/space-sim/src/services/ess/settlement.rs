//! Exact NPC batch deposits and the common due-boundary transaction path.
//! Mirrors dynamicResourceSvc ledger updates through game.ess_* and game.jobs.
//! DBS pressure counts pre-DBS settled base bounty, not scaled rewards or kills.
//! Deposits are gross entitlements; only direct and eventual automatic wallet
//! payments call the existing NPC tax/journal owner. No physical ESS is spawned.

use crate::db::outbox::Outbox;
use infinity_config::ess::{EssConfig, BASIS_POINTS, OUTPUT_SCALE};
use infinity_core::isk::{AmountError, IskAmount};
use infinity_service::call::{db_err, CallError};
use infinity_storage::{dao::ess::{contributions, systems::{self, Row}}, Executor};
use super::{autopay, dbs, timers};


/// Exact floor and remainder without requiring the intermediate product to fit.
/// The native-product fast path covers ordinary balances. The binary fallback
/// maintains remainder < divisor and never constructs a double-width product.
pub(super) fn mul_div(a: u128, b: u128, divisor: u128) -> Result<(u128, u128), CallError> {
    if divisor == 0 { return Err(AmountError.into()); }
    if let Some(product) = a.checked_mul(b) { return Ok((product / divisor, product % divisor)); }
    let whole = (a / divisor).checked_mul(b).ok_or(AmountError)?;
    let a = a % divisor;
    let mut quotient = 0_u128;
    let mut remainder = 0_u128;
    for bit in (0..(u128::BITS - b.leading_zeros())).rev() {
        quotient = quotient.checked_mul(2).ok_or(AmountError)?;
        if remainder >= divisor - remainder {
            remainder -= divisor - remainder;
            quotient = quotient.checked_add(1).ok_or(AmountError)?;
        } else { remainder += remainder; }
        if (b >> bit) & 1 != 0 {
            if remainder >= divisor - a {
                remainder -= divisor - a;
                quotient = quotient.checked_add(1).ok_or(AmountError)?;
            } else { remainder += a; }
        }
    }
    Ok((whole.checked_add(quotient).ok_or(AmountError)?, remainder))
}

pub(crate) async fn credit_in(
    tx: &(impl Executor + ?Sized), outbox: &mut Outbox, sde: &infinity_sde::Sde,
    character: i64, system: i64, amount: IskAmount, now: i64, audience: &[i64],
) -> Result<(), CallError> {
    if sde.ess.systems().binary_search(&system).is_err() {
        return infinity_economy::bounty::npc_money::credit_in(tx, outbox, character, system, amount, now).await;
    }
    let cfg = &infinity_config::game().ess;
    let mut row = systems::lock(tx, system).await.map_err(db_err)?
        .ok_or_else(|| db_err(anyhow::anyhow!("eligible ESS system was not initialized")))?;
    let old_output = row.dbs_output_ppm;
    advance_in(tx, outbox, &mut row, now, cfg).await?;
    let total = amount.checked_mul_ratio(row.dbs_output_ppm as u128, OUTPUT_SCALE as u128).ok_or(AmountError)?;
    if total.is_negative() { return Err(AmountError.into()); }
    let floor = |bp: i64| -> Result<IskAmount, CallError> {
        let cents = mul_div(total.cents() as u128, bp as u128, BASIS_POINTS as u128)?.0;
        IskAmount::from_cents(i128::try_from(cents).map_err(|_| AmountError)?).ok_or_else(|| AmountError.into())
    };
    let direct = floor(cfg.direct_basis_points)?;
    let reserve = floor(cfg.reserve_basis_points)?;
    let main = total.checked_sub(direct).and_then(|left| left.checked_sub(reserve)).ok_or(AmountError)?;
    row.main_bank_isk = row.main_bank_isk.checked_add(main).ok_or(AmountError)?;
    row.reserve_bank_isk = row.reserve_bank_isk.checked_add(reserve).ok_or(AmountError)?;
    row.period_bounty_cents = row.period_bounty_cents.checked_add(amount.cents()).ok_or(AmountError)?;
    row.last_activity_at = now;
    if !main.is_zero() {
        contributions::add(tx, system, row.cycle_id, character, main).await.map_err(db_err)?;
    }
    infinity_economy::bounty::npc_money::credit_in(tx, outbox, character, system, direct, now).await?;
    save_in(tx, outbox, &mut row, old_output, audience).await
}

/// The sole temporal transition path for deposits, durable jobs and restart catch-up.
pub(super) async fn advance_in(
    tx: &(impl Executor + ?Sized), outbox: &mut Outbox, row: &mut Row, now: i64, cfg: &EssConfig,
) -> Result<bool, CallError> {
    let paid = autopay::advance_in(tx, outbox, row, now, cfg).await?;
    Ok(dbs::advance(row, now, cfg)? || paid)
}

pub(super) async fn save_in(
    tx: &(impl Executor + ?Sized), outbox: &mut Outbox, row: &mut Row, old_output: i64, audience: &[i64],
) -> Result<(), CallError> {
    if !systems::save(tx, row).await.map_err(db_err)? {
        return Err(db_err(anyhow::anyhow!("ESS revision changed during settlement")));
    }
    row.revision += 1;
    timers::schedule_in(tx, row).await?;
    for &character in audience {
        if old_output != row.dbs_output_ppm {
            outbox.notify_pilot(character, "OnSystemDynamicBountyStateChanged", vec![
                marshal::Value::Int(row.solar_system_id),
                marshal::Value::Float(row.dbs_output_ppm as f64 / OUTPUT_SCALE as f64),
            ]);
        }
        // Live link projection is performed after commit inside the owning actor.
    }
    outbox.ess(row.clone());
    Ok(())
}
