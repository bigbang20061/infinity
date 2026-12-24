//! Reserve-key consumption and the global open-window unlocker index.
//! Mirrors ESS unlock/key selection over game.items and game.ess_systems.
//! The index holds only character protection identities, never bank balances;
//! jobs remain the sole durable clock and unlocking does not create a link.
use std::{collections::BTreeMap, sync::{Mutex, OnceLock}};
use crate::{client::Client, db::outbox::{Outbox, dispatch_world}};
use infinity_core::{consts::{FLAG_CARGO, IX_STACK_SIZE}, poison::lock_or_exit};
use infinity_service::{call::{CallError, db_err}, identity::Identity, items::{load_items, notify_owner_item_change, notify_owner_item_removed}};
use infinity_storage::dao::{ess::systems::{self, Row}, items::{loading::{Item, ItemQuery}, quantities::{self, QuantityChange}}};
use marshal::Value;
use super::{authority::{self, Business}, settlement, timers};

#[derive(Default)]
struct Index {
    systems: BTreeMap<i64, (i64, Option<i64>)>,
    characters: BTreeMap<i64, i64>,
}
static INDEX: OnceLock<Mutex<Index>> = OnceLock::new();
fn index() -> &'static Mutex<Index> { INDEX.get_or_init(|| Mutex::new(Index::default())) }

pub(crate) fn unlocked_by(character: i64) -> bool {
    lock_or_exit(index().lock()).characters.contains_key(&character)
}
pub(super) fn publish_index(row: &Row) {
    let mut index = lock_or_exit(index().lock());
    if index.systems.get(&row.solar_system_id).is_some_and(|(revision, _)| *revision > row.revision) { return; }
    if let Some((_, Some(old))) = index.systems.get(&row.solar_system_id).copied() {
        if let Some(count) = index.characters.get_mut(&old) {
            *count -= 1;
            if *count == 0 { index.characters.remove(&old); }
        }
    }
    let character = (row.reserve_pulses_remaining > 0).then_some(row.unlocker_char_id).flatten();
    if let Some(character) = character { *index.characters.entry(character).or_default() += 1; }
    index.systems.insert(row.solar_system_id, (row.revision, character));
}
pub(super) fn reset_index() { *lock_or_exit(index().lock()) = Index::default(); }

pub(super) fn close(row: &mut Row) {
    row.reserve_pulses_total = 0;
    row.reserve_pulses_remaining = 0;
    row.reserve_active_links = 0;
    row.unlocker_char_id = None;
    row.vault_open = false;
}

pub(super) async fn unlock(c: &Client, identity: &Identity, key_type: i64) -> Result<(), CallError> {
    let system = identity.system_id.filter(|_| identity.station_id.is_none()).ok_or_else(authority::refused)?;
    let ship = identity.ship_id.ok_or_else(authority::refused)?;
    let character = identity.char_id;
    let pulses = c.sde.ess.reserve_key(system, key_type)
        .ok_or_else(|| infinity_service::call::notify_error(infinity_core::messages::ess::WRONG_KEY))?.total_pulses;
    let expected = systems::read(&c.db, system).await.map_err(db_err)?.ok_or_else(authority::refused)?;
    let mut business = Business::begin(&c.world, &expected, &[(character, ship)]).await?;
    let now = c.world.with(system, move |s| s.ess_unlock_admission(character, ship).then(|| s.ess_now())).await.flatten().ok_or_else(authority::refused)?;
    let audience = timers::audience(&c.world, system).await;
    let region = c.sde.map.system(system).and_then(|home| home.region_id).ok_or_else(authority::refused)?;
    let regional: Vec<_> = c.world.online_sessions().into_iter().filter(|session| {
        session.system_id.and_then(|id| c.sde.map.system(id).and_then(|home| home.region_id))
            .or_else(|| session.station_id.and_then(|id| c.sde.map.station(id).and_then(|home| home.region_id))) == Some(region)
    }).map(|session| session.character_id).collect();
    let settle = business.holds.settlement();
    let sde = c.sde.clone();
    let capacity = *business.cargo.get(&ship).ok_or_else(authority::refused)?;
    business.holds.may_execute();
    let result = c.db.transaction(|tx, outbox: &mut Outbox| {
        let (settle, audience, regional, sde) = (settle.clone(), audience.clone(), regional.clone(), sde.clone());
        Box::pin(async move {
            settle.lock_roots_in(tx).await?;
            settle.settle_in(tx, outbox).await?;
            if crate::services::inventory::hold_storage::bind_hull(tx, &sde, character, &capacity).await?.is_none() {
                return Err(authority::refused());
            }
            let mut row = systems::lock(tx, system).await.map_err(db_err)?.ok_or_else(authority::refused)?;
            let output = row.dbs_output_ppm;
            settlement::advance_in(tx, outbox, &mut row, now, &infinity_config::game().ess).await?;
            if row.reserve_pulses_remaining != 0 {
                return Err(infinity_service::call::notify_error(infinity_core::messages::ess::RESERVE_BANK_OPEN));
            }
            if row.reserve_bank_isk.cents() < super::main_bank::MINIMUM_BOND_CENTS { return Err(authority::refused()); }
            let mut cargo = load_items(tx, &sde, ItemQuery::LocationOwner(ship, character)).await.map_err(db_err)?;
            cargo.sort_unstable_by_key(|item| item.item_id);
            let key = cargo.into_iter().find(|item| i64::from(item.type_id) == key_type && item.flag_id == FLAG_CARGO && item.quantity > 0 && !item.singleton)
                .ok_or_else(|| infinity_service::call::notify_error(infinity_core::messages::ess::KEY_UNAVAILABLE))?;
            if !infinity_storage::dao::items::reservations::reserved(tx, &[key.item_id]).await.map_err(db_err)?.is_empty() {
                return Err(infinity_service::call::notify_error(infinity_core::messages::ess::KEY_UNAVAILABLE));
            }
            let left = (key.quantity > 1).then_some(key.quantity - 1);
            if !quantities::apply(tx, &BTreeMap::from([(key.item_id, QuantityChange::new(&key, left))])).await.map_err(db_err)? { return Err(authority::refused()); }
            if let Some(quantity) = left {
                notify_owner_item_change(outbox, &Item { quantity, ..key.clone() }, character, vec![(IX_STACK_SIZE, Value::Int(key.quantity))]);
            } else { notify_owner_item_removed(outbox, key, character); }
            settle.refresh_cargo_on_commit(outbox);
            row.reserve_pulses_total = pulses;
            row.reserve_pulses_remaining = pulses;
            row.reserve_last_pulse_at = Some(now);
            row.reserve_active_links = 0;
            row.unlocker_char_id = Some(character);
            row.vault_open = true;
            for &target in &regional { outbox.notify_pilot(target, "OnReserveBankUnlock", vec![Value::dict([("regionID", Value::Int(region))])]); }
            settlement::save_in(tx, outbox, &mut row, output, &audience).await?;
            Ok(row)
        })
    }, |row, outbox| async {
        publish_index(&row);
        c.world.with(system, move |s| s.ess_update(row)).await;
        dispatch_world((), outbox, &c.world)?;
        crate::scheduler::wake();
        crate::services::crimewatch::pvp_activate(&c.world, character);
        Ok(())
    }).await;
    business.holds.finish(&c.db, &c.world, result, &[]).await
}
