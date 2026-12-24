//! Startup-only persistent ESS system and deadline seeding from resident SDE.
//! Mirrors the eligible-system ledger inventory consumed by dynamicResourceSvc.
//! Uses game.ess_systems, the item-ID sequence and game.jobs. Restart clears
//! online link counts, rebuilds the cross-system unlocker protection index and
//! seeds each open reserve window without changing its absolute pulse deadline.

use std::sync::Arc;
use crate::{db::{Db, outbox::Outbox}, scheduler};
use infinity_core::{isk::{AmountError, IskAmount}, time::{filetime_now, filetime_ticks_from_seconds}};
use infinity_service::call::{db_err, CallError};
use infinity_storage::dao::ess::systems::{self, Row};

pub async fn run(db: &Db, sde: &Arc<infinity_sde::Sde>) -> Result<(), CallError> {
    let _market = infinity_economy::market::lock().await;
    let now = filetime_now();
    let cfg = &infinity_config::game().ess;
    let next_autopay = now.checked_add(filetime_ticks_from_seconds(cfg.autopayment_interval_seconds)).ok_or(AmountError)?;
    let next_dbs = now.checked_add(filetime_ticks_from_seconds(cfg.time_interval_seconds)).ok_or(AmountError)?;
    super::reserve::reset_index();
    for &system in sde.ess.systems() {
        let row = db.transaction(|tx, _: &mut Outbox| {
            Box::pin(async move {
                let initial = Row {
                    solar_system_id: system, ess_item_id: 0, dbs_output_ppm: cfg.equilibrium_ppm,
                    beacon_item_id: None, gate_item_id: None, unlocker_char_id: None,
                    main_bank_isk: IskAmount::ZERO, reserve_bank_isk: IskAmount::ZERO,
                    cycle_id: 0, cycle_started_at: now, next_autopay_at: next_autopay,
                    dbs_period_id: 0, dbs_period_started_at: now, next_dbs_at: next_dbs,
                    period_bounty_cents: 0, last_activity_at: now,
                    reserve_pulses_total: 0, reserve_pulses_remaining: 0,
                    reserve_last_pulse_at: None, reserve_active_links: 0, vault_open: false, revision: 0,
                };
                systems::insert(tx, &initial).await.map_err(db_err)?;
                let mut row = systems::read(tx, system).await.map_err(db_err)?
                    .ok_or_else(|| db_err(anyhow::anyhow!("ESS startup row missing after insertion")))?;
                let output = row.dbs_output_ppm.clamp(cfg.min_output_ppm, cfg.max_output_ppm);
                let elapsed = super::reserve_jobs::advance_empty(&mut row, now);
                if elapsed || output != row.dbs_output_ppm || row.reserve_active_links != 0 {
                    row.dbs_output_ppm = output;
                    row.reserve_active_links = 0;
                    if !systems::save(tx, &row).await.map_err(db_err)? {
                        return Err(db_err(anyhow::anyhow!("ESS startup revision changed while applying output bounds")));
                    }
                    row.revision += 1;
                }
                super::timers::seed_in(tx, &row, now).await?;
                Ok(row)
            })
        }, |row, _| async { scheduler::wake(); Ok(row) }).await?;
        super::reserve::publish_index(&row);
    }
    Ok(())
}
