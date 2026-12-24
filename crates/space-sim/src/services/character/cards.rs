//! Inventory-backed character rename and resculpt activation for userSvc.
//! Mirrors character_rename_svc.py and menuSvcExtras/menuFunctions.py. Uses
//! game.characters and game.items in one transaction; no entitlement stacking,
//! corporation inventory, nested containers or remote assets are supported.
use crate::{client::Client, db::outbox::{dispatch_world, Outbox}, services::combat::loaded::LoadedHolds};
use infinity_core::{consts::{FLAG_CARGO, FLAG_HANGAR, IX_STACK_SIZE}, messages};
use infinity_service::{call::{db_err, notify_error, Call, CallError, CallResult}, items::{load_items, notify_owner_item_change, notify_owner_item_removed}};
use infinity_social::character::{recustomization, rename};
use infinity_storage::dao::{characters, items::{loading::ItemQuery, parent_locks::{LockRequest, LockStrength}, quantities::{self, QuantityChange}, reservations}};
use marshal::Value;
use std::{collections::BTreeMap, sync::Arc};

/// inventorycommon/const.py: typeRenameCard; the client has no bound variant.
const TYPE_RENAME_CARD: i32 = 78884;
/// inventorycommon/const.py: typeReSculptToken.
const TYPE_RESCULPT_TOKEN: i32 = 34132;
/// inventorycommon/const.py: typeBoundReSculptToken.
const TYPE_BOUND_RESCULPT_TOKEN: i32 = 89956;

fn refuse() -> CallError { notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "userSvc" || !matches!(call.method, "ActivateRenameCard" | "ActivateCharacterReSculpt") { return None; }
    Some(activate(c, call).await)
}

async fn activate(c: &mut Client, call: &Call<'_>) -> CallResult {
    let is_rename = call.method == "ActivateRenameCard";
    let (item_id, name) = match (is_rename, call.args) {
        (true, [item, name]) => (item.as_int().filter(|id| *id > 0).ok_or_else(refuse)?, Some(name.as_text().ok_or_else(refuse)?)),
        (false, [item]) => (item.as_int().filter(|id| *id > 0).ok_or_else(refuse)?, None),
        _ => return Err(refuse()),
    };
    let character = c.session.int("charid").filter(|id| *id > 0).ok_or_else(refuse)?;
    if let Some(name) = &name { rename::validate_name(name)?; }
    let name: Option<Arc<str>> = name.map(|name| Arc::from(name.as_ref()));
    let user = c.login.user_id;
    let station = c.session.int("stationid");
    let ship = c.session.int("shipid").filter(|id| *id > 0);
    let engaged = if station.is_none() { c.session.int("solarsystemid").zip(ship) } else { None };
    let world = c.world.clone();
    let armed = LoadedHolds::arm(&world, engaged.as_slice(), refuse()).await?;
    let _ships = world.lock_ships(ship.as_slice()).await;
    let mut holds = LoadedHolds::lock(&world, armed, refuse()).await?;
    let settlement = holds.settlement();
    let observers: Arc<[i64]> = if is_rename { world.online_pilots().into() } else { Arc::from([]) };
    let sde = Arc::clone(&c.sde);
    let in_space = engaged.is_some();
    holds.may_execute();
    let result = c.db.transaction(|tx, outbox: &mut Outbox| {
        let settlement = settlement.clone();
        let observers = Arc::clone(&observers);
        let name = name.clone();
        let sde = Arc::clone(&sde);
        Box::pin(async move {
            let pilot = characters::newbie::lock(tx, character).await.map_err(db_err)?.ok_or_else(refuse)?;
            if pilot.user_id != user || pilot.station_id != station || pilot.ship_id != ship { return Err(refuse()); }
            let mut requests = settlement.item_requests();
            requests.push(LockRequest { item_id, strength: LockStrength::Update });
            if let Some(ship) = ship { requests.push(LockRequest { item_id: ship, strength: LockStrength::Update }); }
            let locks = infinity_service::items::custody::lock_items(tx, &sde, &requests, &settlement.removed_items()).await?;
            settlement.settle_in(tx, outbox).await?;
            let item = load_items(tx, &sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.into_iter().next().ok_or_else(refuse)?;
            let in_hangar = station.is_some_and(|station| item.location_id == station) && item.flag_id == FLAG_HANGAR;
            let in_cargo = station.is_none() && in_space && ship == Some(item.location_id) && item.flag_id == FLAG_CARGO
                && locks.row(item.location_id).is_some_and(|hull| hull.owner_id == character);
            let valid_type = if is_rename { item.type_id == TYPE_RENAME_CARD }
                else { matches!(item.type_id, TYPE_RESCULPT_TOKEN | TYPE_BOUND_RESCULPT_TOKEN) };
            if item.owner_id != character || item.quantity < 1 || !valid_type || !(in_hangar || in_cargo)
                || locks.row(item_id).is_some_and(|row| row.binding_owner.is_some_and(|owner| owner != character))
                || !reservations::reserved(tx, &[item_id]).await.map_err(db_err)?.is_empty() { return Err(refuse()); }
            let update = if let Some(name) = name.as_deref() {
                Some(rename::rename_in(tx, outbox, character, user, name, &observers, false).await?)
            } else {
                let state = characters::recustomization::state(tx, character, user).await.map_err(db_err)?.ok_or_else(refuse)?;
                // The permission is a single paperdoll state, not a count. Never
                // overwrite another pending editor or consume a second token.
                if state != recustomization::NO_RECUSTOMIZATION { return Err(notify_error(messages::character_profile::RECUSTOMIZATION_UNAVAILABLE)); }
                if !characters::recustomization::grant(tx, character, recustomization::RESCULPTING).await.map_err(db_err)? { return Err(refuse()); }
                outbox.notify_pilot(character, "OnCharacterHandler", vec![]);
                None
            };
            let quantity = (item.quantity > 1).then_some(item.quantity - 1);
            if !quantities::apply(tx, &BTreeMap::from([(item_id, QuantityChange::new(&item, quantity))])).await.map_err(db_err)? { return Err(refuse()); }
            if let Some(quantity) = quantity {
                let previous = item.quantity;
                let mut item = item;
                item.quantity = quantity;
                notify_owner_item_change(outbox, &item, character, [(IX_STACK_SIZE, Value::Int(previous))]);
            } else { notify_owner_item_removed(outbox, item, character); }
            settlement.refresh_cargo_on_commit(outbox);
            Ok(update)
        })
    }, |update, outbox| std::future::ready(dispatch_world(update, outbox, &world))).await;
    let update = holds.finish(&c.db, &world, result, &[]).await?;
    if let Some(update) = update { super::profile_updates::apply(c, &update); }
    Ok(Value::None)
}

#[cfg(all(test, feature = "tests-services"))]
mod tests;
