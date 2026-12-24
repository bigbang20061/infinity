//! ESS link RPC mechanics on the existing economy and ship boundaries.
//! Mirrors dynamicResourceSvc's link/unlink actions. Persistent rows authorize
//! bank access; the system actor alone owns online links and simulation time.
use crate::{client::Client, db::outbox::{Outbox, dispatch_world}, space::ess::{Bank, Link}};
use infinity_service::{call::{CallError, db_err}, identity::Identity};
use infinity_storage::dao::ess::systems;
use super::{authority::{self, Business}, notifications, settlement, timers};

pub(super) async fn link(c: &Client, identity: &Identity, bank: Bank) -> Result<(), CallError> {
    let system = identity.system_id.filter(|_| identity.station_id.is_none()).ok_or_else(authority::refused)?;
    let ship = identity.ship_id.ok_or_else(authority::refused)?;
    let character = identity.char_id;
    let expected = systems::read(&c.db, system).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    let mut business = Business::begin(&c.world, &expected, &[(character, ship)]).await?;
    let candidate = c.world.with(system, move |s| s.ess_link_admission(character, ship, bank)).await.flatten()
        .ok_or_else(|| infinity_service::call::notify_error(infinity_core::messages::ess::LINK_REFUSED))?;
    let now = candidate.started;
    let audience = timers::audience(&c.world, system).await;
    let count = c.world.with(system, |s| s.ess_links(Bank::Reserve).len() as i64).await.unwrap_or(0);
    let settle = business.holds.settlement();
    business.holds.may_execute();
    let result = c.db.transaction(|tx, outbox: &mut Outbox| {
        let (settle, audience, candidate) = (settle.clone(), audience.clone(), candidate.clone());
        Box::pin(async move {
            settle.lock_roots_in(tx).await?;
            settle.settle_in(tx, outbox).await?;
            let mut row = systems::lock(tx, system).await.map_err(db_err)?.ok_or_else(authority::refused)?;
            let output = row.dbs_output_ppm;
            settlement::advance_in(tx, outbox, &mut row, now, &infinity_config::game().ess).await?;
            if bank == Bank::Main && super::main_bank::budget(row.main_bank_isk)?.cents() < super::main_bank::MINIMUM_BOND_CENTS {
                return Err(infinity_service::call::notify_error(infinity_core::messages::ess::MAIN_BANK_EMPTY));
            }
            if bank == Bank::Reserve && row.reserve_pulses_remaining == 0 {
                return Err(infinity_service::call::notify_error(infinity_core::messages::ess::RESERVE_BANK_LOCKED));
            }
            row.reserve_active_links = count + i64::from(bank == Bank::Reserve);
            notifications::linked(outbox, &row, &candidate, &audience);
            settlement::save_in(tx, outbox, &mut row, output, &audience).await?;
            Ok(row)
        })
    }, |row, outbox| {
        let candidate: Link = candidate.clone();
        async move {
            let installed = c.world.with(system, move |s| { s.ess_update(row); s.ess_install_link(candidate) }).await.unwrap_or(false);
            if !installed { return Err(authority::refused()); }
            dispatch_world((), outbox, &c.world)?;
            crate::services::crimewatch::pvp_activate(&c.world, character);
            Ok(())
        }
    }).await;
    business.holds.finish(&c.db, &c.world, result, &[]).await
}

pub(super) async fn unlink(c: &Client, identity: &Identity, bank: Bank) -> Result<(), CallError> {
    let Some(system) = identity.system_id else { return Ok(()); };
    let character = identity.char_id;
    let _market = infinity_economy::market::lock().await;
    let removed = c.world.with(system, move |s| {
        let row = s.ess_row()?.clone();
        let link = s.ess_links(bank).into_iter().find(|link| link.character == character)?;
        s.ess_finish_link(link.id).then_some((row, link))
    }).await.flatten();
    if let Some((row, link)) = removed {
        notifications::disconnect_locked(&c.world, row, link, crate::space::ess::links::REASON_MANUAL).await?;
    }
    Ok(())
}
