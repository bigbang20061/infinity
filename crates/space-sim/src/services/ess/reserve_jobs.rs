//! Persistent reserve-bank pulse jobs on the common scheduler.
//! Mirrors the one-based ESS payout curve and minute releases. Loaded actors
//! authorize simulation time and freeze recipients; unloaded windows spend
//! empty pulses from their absolute durable deadline, never offline awards.
use std::{future::Future, pin::Pin, sync::{Arc, atomic::Ordering}};
use crate::{db::{Db, outbox::{Outbox, dispatch_world}}, scheduler::{self, Registration}, space::{World, ess::Bank}};
use infinity_config::ess::EssConfig;
use infinity_core::{isk::{IskAmount, AmountError}, time::{filetime_now, filetime_ticks_from_seconds}};
use infinity_service::call::{CallError, db_err};
use infinity_storage::{Executor, dao::{ess::{systems::{self, Row}, history}, jobs}, jobs::Job};
use serde::{Serialize, Deserialize};
use super::{authority::{self, Business}, settlement, timers, reserve};

const KIND: &str = "ess.reserve";
#[derive(Clone, Serialize, Deserialize)]
struct Payload { system: i64, last: i64, remaining: i64 }

pub(super) fn registration() -> Registration { scheduler::register(KIND, handle) }
fn pulse_at(last: i64) -> i64 {
    last + filetime_ticks_from_seconds(infinity_config::game().ess.reserve_pulse_interval_seconds)
}
fn job(row: &Row) -> Result<Option<Job>, CallError> {
    if row.reserve_pulses_remaining == 0 { return Ok(None); }
    let last = row.reserve_last_pulse_at.ok_or_else(authority::refused)?;
    let payload = Payload { system: row.solar_system_id, last, remaining: row.reserve_pulses_remaining };
    Ok(Some(Job { id: format!("{KIND}:{}:{last}:{}", payload.system, payload.remaining), kind: KIND.into(),
        due_at: pulse_at(last),
        payload: serde_json::to_string(&payload).map_err(db_err)? }))
}
pub(super) async fn schedule_in(ex: &(impl Executor + ?Sized), row: &Row) -> Result<(), CallError> {
    if let Some(job) = job(row)? { scheduler::schedule(ex, &job).await.map_err(db_err)?; }
    Ok(())
}
pub(super) async fn seed_in(ex: &(impl Executor + ?Sized), row: &Row, now: i64) -> Result<(), CallError> {
    if let Some(job) = job(row)? { jobs::seed(ex, &job, now).await.map_err(db_err)?; }
    Ok(())
}

/// Spend elapsed cold releases before new pilots can link. Reconnecting never
/// receives an award for a pulse that elapsed with no system actor.
pub(super) fn advance_empty(row: &mut Row, now: i64) -> bool {
    if row.reserve_pulses_remaining == 0 { return false; }
    let Some(last) = row.reserve_last_pulse_at else { return false; };
    let interval = filetime_ticks_from_seconds(infinity_config::game().ess.reserve_pulse_interval_seconds);
    let spent = ((now - last).max(0) / interval).min(row.reserve_pulses_remaining);
    if spent == 0 { return false; }
    row.reserve_pulses_remaining -= spent;
    row.reserve_last_pulse_at = Some(last + spent * interval);
    row.reserve_active_links = 0;
    if row.reserve_pulses_remaining == 0 || row.reserve_bank_isk.cents() < super::main_bank::MINIMUM_BOND_CENTS { reserve::close(row); }
    true
}

/// Client dynamicresources/common/ess/formulas.py: GetPayout, with floor cents.
fn payout(pulse: i64, total: i64, cfg: &EssConfig) -> Result<IskAmount, CallError> {
    let window = total as f64 / cfg.reserve_window_access_factor;
    let p = pulse as f64;
    let curve = cfg.reserve_bank_max_payout_isk as f64 * if p < window {
        (p / window).powf(cfg.reserve_payout_exponent_lead)
    } else { (window / p).powf(cfg.reserve_payout_exponent_tail) } + cfg.reserve_payout_padding_value;
    let amount = IskAmount::from_isk(curve)?;
    // from_isk rounds nearest; remove that final cent if it exceeded the curve.
    if amount.wire_isk() > curve { amount.checked_sub(IskAmount::from_cents(1).ok_or(AmountError)?).ok_or_else(|| AmountError.into()) }
    else { Ok(amount) }
}

fn handle(db: Db, world: Arc<World>, claimed: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: Payload = serde_json::from_str(&claimed.payload)?;
        anyhow::ensure!(claimed.kind == KIND && claimed.id == format!("{KIND}:{}:{}:{}", payload.system, payload.last, payload.remaining), "invalid ESS reserve job identity");
        // Scheduler retries may move job.due_at, never the bank's absolute clock.
        let due = pulse_at(payload.last);
        advance(&db, &world, payload, due).await.map_err(|error| anyhow::anyhow!("ESS reserve pulse failed: {error:?}"))
    })
}

async fn advance(db: &Db, world: &Arc<World>, expected: Payload, due: i64) -> Result<(), CallError> {
    let system = expected.system;
    let Some(row) = systems::read(db, system).await.map_err(db_err)? else { return Ok(()); };
    if row.reserve_last_pulse_at != Some(expected.last) || row.reserve_pulses_remaining != expected.remaining { return Ok(()); }
    let links = world.with(system, |s| s.ess_links(Bank::Reserve)).await.unwrap_or_default();
    let pilots: Vec<_> = links.iter().map(|link| (link.character, link.ship)).collect();
    let mut business = Business::begin(world, &row, &pilots).await?;
    let frozen = links.clone();
    let now = world.with(system, move |s| {
        let current = s.ess_links(Bank::Reserve);
        if current.iter().map(|link| link.id).ne(frozen.iter().map(|link| link.id)) { return Err(authority::refused()); }
        let now = s.ess_now();
        if now < due { return Err(authority::refused()); }
        Ok(now)
    }).await.transpose()?.unwrap_or_else(filetime_now);
    if now < due { return Err(authority::refused()); }
    let audience = timers::audience(world, system).await;
    let settle = business.holds.settlement();
    let cargo = business.cargo.clone();
    let sde = world.sde().clone();
    business.holds.may_execute();
    let result = db.transaction(|tx, outbox: &mut Outbox| {
        let (links, settle, cargo, audience, expected, sde) = (links.clone(), settle.clone(), cargo.clone(), audience.clone(), expected.clone(), sde.clone());
        Box::pin(async move {
            settle.lock_roots_in(tx).await?;
            settle.settle_in(tx, outbox).await?;
            let Some(mut row) = systems::lock(tx, system).await.map_err(db_err)? else { return Ok(()); };
            if row.reserve_last_pulse_at != Some(expected.last) || row.reserve_pulses_remaining != expected.remaining { return Ok(()); }
            if links.iter().any(|link| !link.live.load(Ordering::Acquire)) { return Err(authority::refused()); }
            let output = row.dbs_output_ppm;
            settlement::advance_in(tx, outbox, &mut row, now, &infinity_config::game().ess).await?;
            let pulse = row.reserve_pulses_total - row.reserve_pulses_remaining + 1;
            row.reserve_pulses_remaining -= 1;
            row.reserve_last_pulse_at = Some(due);
            if !links.is_empty() {
                let budget = payout(pulse, row.reserve_pulses_total, &infinity_config::game().ess)?.min(row.reserve_bank_isk);
                let n = links.len() as i128;
                let share = budget.cents() / n;
                let remainder = budget.cents() % n;
                settle.refresh_cargo_on_commit(outbox);
                // Character order selects the extra cents; hull order acquires SQL locks.
                let mut recipients: Vec<_> = links.iter().enumerate().map(|(index, link)|
                    (link, share + i128::from((index as i128) < remainder))).collect();
                recipients.sort_unstable_by_key(|(link, _)| link.ship);
                for (link, cents) in recipients {
                    let capacity = cargo.get(&link.ship).ok_or_else(authority::refused)?;
                    let issued = super::bonds::issue_in(tx, outbox, &sde, link.character, capacity,
                        IskAmount::from_cents(cents).ok_or(AmountError)?).await?;
                    if issued.inventory_full { outbox.notify_pilot(link.character, "OnEssReserveBankInventoryFull", vec![]); }
                    if !issued.amount.is_zero() {
                        row.reserve_bank_isk = row.reserve_bank_isk.checked_sub(issued.amount).ok_or(AmountError)?;
                        history::record_theft(tx, system, true, link.character, issued.amount, due).await.map_err(db_err)?;
                    }
                }
            }
            row.reserve_active_links = links.len() as i64;
            if row.reserve_pulses_remaining == 0 || row.reserve_bank_isk.cents() < super::main_bank::MINIMUM_BOND_CENTS { reserve::close(&mut row); }
            settlement::save_in(tx, outbox, &mut row, output, &audience).await?;
            Ok(())
        })
    }, |(), outbox| async {
        scheduler::wake();
        dispatch_world((), outbox, world)
    }).await;
    business.holds.finish(db, world, result, &[]).await
}
