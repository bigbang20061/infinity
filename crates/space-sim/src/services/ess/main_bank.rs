//! Main-bank completion with due-first autopay and exact bond-backed deductions.
//! Mirrors the ESS hack-success/disconnect protocol. Uses game.ess_* and shared
//! cargo issuance; no wallet theft credit, zero theft rows or detached timer exists.
use std::sync::{Arc, atomic::Ordering};
use crate::{db::outbox::{Outbox, dispatch_world}, space::{World, ess::Link}};
use infinity_config::ess::BASIS_POINTS;
use infinity_core::isk::{IskAmount, AmountError};
use infinity_service::call::{CallError, db_err};
use infinity_storage::dao::ess::{systems, history, contributions};
use super::{authority::{self, Business}, settlement, notifications, timers};

/// The smallest SDE encrypted bond has a face value of 10,000 ISK.
pub(super) const MINIMUM_BOND_CENTS: i128 = 1_000_000;

pub(super) fn budget(main: IskAmount) -> Result<IskAmount, CallError> {
    let bp = infinity_config::game().ess.main_theft_payout_basis_points;
    let (cents, _) = settlement::mul_div(main.cents() as u128, bp as u128, BASIS_POINTS as u128)?;
    IskAmount::from_cents(cents as i128).ok_or_else(|| AmountError.into())
}

pub(crate) async fn complete(world: Arc<World>, link: Link) {
    if let Err(error) = settle(&world, &link).await {
        tracing::warn!(system = link.system, character = link.character, ?error, "ESS main-bank completion failed");
        let id = link.id;
        let old = world.with(link.system, move |s| {
            let row = s.ess_row()?.clone();
            s.ess_finish_link(id).then_some(row)
        }).await.flatten();
        if let Some(row) = old { notifications::disconnect(world, row, link, crate::space::ess::links::REASON_LEFT).await; }
    }
}

async fn settle(world: &Arc<World>, link: &Link) -> Result<(), CallError> {
    let system = link.system;
    let expected = world.with(system, |s| s.ess_row().cloned()).await.flatten().ok_or_else(authority::refused)?;
    let mut business = Business::begin(world, &expected, &[(link.character, link.ship)]).await?;
    let id = link.id;
    let now = world.with(system, move |s| s.ess_link(id).filter(|current| s.ess_now() >= current.completes).map(|_| s.ess_now()))
        .await.flatten().ok_or_else(authority::refused)?;
    let audience = timers::audience(world, system).await;
    let cargo = *business.cargo.get(&link.ship).ok_or_else(authority::refused)?;
    let settle = business.holds.settlement();
    let sde = world.sde().clone();
    business.holds.may_execute();
    let result = world.db().transaction(|tx, outbox: &mut Outbox| {
        let (settle, audience, link, sde) = (settle.clone(), audience.clone(), link.clone(), sde.clone());
        Box::pin(async move {
            if !link.live.load(Ordering::Acquire) { return Err(authority::refused()); }
            settle.lock_roots_in(tx).await?;
            settle.settle_in(tx, outbox).await?;
            let mut row = systems::lock(tx, system).await.map_err(db_err)?.ok_or_else(authority::refused)?;
            let output = row.dbs_output_ppm;
            settlement::advance_in(tx, outbox, &mut row, now, &infinity_config::game().ess).await?;
            let old = row.main_bank_isk;
            let issued = super::bonds::issue_in(tx, outbox, &sde, link.character, &cargo, budget(old)?).await?;
            if !issued.amount.is_zero() {
                let bp = infinity_config::game().ess.main_theft_payout_basis_points;
                let (destroyed, _) = settlement::mul_div(issued.amount.cents() as u128, (BASIS_POINTS - bp) as u128, bp as u128)?;
                let remaining = old.checked_sub(issued.amount).ok_or(AmountError)?;
                let destroyed = destroyed.min(remaining.cents() as u128) as i128;
                settle.refresh_cargo_on_commit(outbox);
                row.main_bank_isk = remaining.checked_sub(IskAmount::from_cents(destroyed).ok_or(AmountError)?).ok_or(AmountError)?;
                contributions::scale(tx, system, row.cycle_id, old, row.main_bank_isk).await.map_err(db_err)?;
                history::record_theft(tx, system, false, link.character, issued.amount, now).await.map_err(db_err)?;
                let payload = vec![notifications::result(&row, &link, None)];
                for &character in &audience { outbox.notify_pilot(character, "OnMainBankPlayerHackSuccess", payload.clone()); }
            } else {
                notifications::disconnected(outbox, &row, &link, crate::space::ess::links::REASON_LEFT, &audience);
            }
            settlement::save_in(tx, outbox, &mut row, output, &audience).await?;
            Ok(())
        })
    }, |(), outbox| async move {
        world.with(system, move |s| { s.ess_finish_link(id); }).await;
        dispatch_world((), outbox, world)
    }).await;
    business.holds.finish(world.db(), world, result, &[]).await
}
