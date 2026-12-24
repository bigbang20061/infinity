//! Gross main-bank automatic distributions, using exact largest remainders.
//! Mirrors the ESS automatic-payment consumer using contributions, autopay history
//! and the existing NPC wallet/tax journals. Reserve funds and theft history are
//! untouched; no linking or physical bank interaction is supported here.

use crate::db::outbox::Outbox;
use infinity_config::ess::EssConfig;
use infinity_core::{isk::{AmountError, IskAmount}, time::filetime_ticks_from_seconds};
use infinity_service::call::{db_err, CallError};
use infinity_storage::{dao::ess::{contributions, history, systems::Row}, Executor};

pub(super) async fn advance_in(
    tx: &(impl Executor + ?Sized), outbox: &mut Outbox, row: &mut Row, now: i64, cfg: &EssConfig,
) -> Result<bool, CallError> {
    if now < row.next_autopay_at { return Ok(false); }
    let contributors = contributions::list(tx, row.solar_system_id, row.cycle_id).await.map_err(db_err)?;
    if !row.main_bank_isk.is_zero() {
        for (character, cents, _) in allocate(row.main_bank_isk, contributors)? {
            if cents == 0 { continue; }
            let gross = IskAmount::from_cents(i128::try_from(cents).map_err(|_| AmountError)?).ok_or(AmountError)?;
            infinity_economy::bounty::npc_money::credit_in(tx, outbox, character, row.solar_system_id, gross, now).await?;
            history::record_autopay(tx, row.solar_system_id, row.cycle_id, character, gross, now).await.map_err(db_err)?;
        }
    }
    contributions::clear(tx, row.solar_system_id, row.cycle_id).await.map_err(db_err)?;
    row.main_bank_isk = IskAmount::ZERO;
    let interval = filetime_ticks_from_seconds(cfg.autopayment_interval_seconds);
    let elapsed = (now - row.next_autopay_at) / interval + 1;
    row.cycle_id = row.cycle_id.checked_add(elapsed).ok_or(AmountError)?;
    row.cycle_started_at = row.next_autopay_at.checked_add((elapsed - 1).checked_mul(interval).ok_or(AmountError)?).ok_or(AmountError)?;
    row.next_autopay_at = row.cycle_started_at.checked_add(interval).ok_or(AmountError)?;
    Ok(true)
}

fn allocate(bank: IskAmount, contributors: Vec<contributions::Row>) -> Result<Vec<(i64, u128, u128)>, CallError> {
    let total = contributors.iter().try_fold(0_u128, |sum, entry| {
        sum.checked_add(entry.amount.cents() as u128).ok_or(AmountError)
    })?;
    if total == 0 { return Err(db_err(anyhow::anyhow!("funded ESS main bank has no contributors"))); }
    let bank = bank.cents() as u128;
    let mut allocations = Vec::with_capacity(contributors.len());
    let mut allocated = 0_u128;
    for entry in contributors {
        let (cents, remainder) = super::settlement::mul_div(bank, entry.amount.cents() as u128, total)?;
        allocated = allocated.checked_add(cents).ok_or(AmountError)?;
        allocations.push((entry.character_id, cents, remainder));
    }
    // Highest remainder first; equal remainders award the lower character ID.
    allocations.sort_unstable_by(|a, b| b.2.cmp(&a.2).then(a.0.cmp(&b.0)));
    let extra = usize::try_from(bank.checked_sub(allocated).ok_or(AmountError)?).map_err(|_| AmountError)?;
    for entry in allocations.iter_mut().take(extra) { entry.1 += 1; }
    // Keep wallet and audit writes in character primary-key order.
    allocations.sort_unstable_by_key(|entry| entry.0);
    Ok(allocations)
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;
