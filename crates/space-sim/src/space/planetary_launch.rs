//! Command-centre cargo in orbit, as addressed by eve/client/script/ui/shared/neocom/journal.py
//! and shared/planet/planetWindow.py. The journal uses launchID for warp, itemID for approach.
//! game.items, loot_rights, persistent_debris and jobs own custody, projection and decay;
//! game.pi_launches survives expiry, not collection. No independent polling or loot generation.
//! The server chooses a deterministic orbit clear of mapped bodies and live launches;
//! transient ship traffic is not a placement reservation.
use std::{collections::BTreeMap, sync::Arc};

use infinity_core::{consts::{FILETIME_DAY, GROUP_PLANET}, messages, time::filetime_now};
use infinity_sde::{Sde, planetary::TYPE_LAUNCH_CONTAINER};
use infinity_service::call::{CallError, db_err, notify_error};
use infinity_storage::{Executor, dao::{
    items::{creation, facwar, inventory, loot_rights, persistent_debris::{self, DebrisKind, DebrisMeta}, transfers},
    planetary::launch::{self, Launch},
}};
use rand::{SeedableRng, rngs::StdRng};
use rand_distr::{Distribution, UnitSphere};

use super::{World, V3, add, dist, scale};
use crate::{db::outbox::Outbox, scheduler, services::{inventory::persistent_debris as expiry, planetary}};

/// Client common/lib/appConst.py and planetWindow.py: five days from launch.
const LIFETIME: i64 = 5 * FILETIME_DAY;
/// Server orbital shell, metres above the surface.
const ALTITUDE: f64 = 1_000_000.0;
/// Bound the deterministic rejection sampler even on a fully obstructed shell.
const DIRECTIONS: usize = 64;

fn refused() -> CallError { notify_error(messages::ITEM_NOT_AT_ORIGINAL_LOCATION) }

fn orbit(id: i64, centre: V3, radius: f64, clear: impl Fn(V3) -> bool) -> Option<V3> {
    if !radius.is_finite() || radius <= 0.0 { return None; }
    let mut rng = StdRng::seed_from_u64(id as u64);
    (0..DIRECTIONS).map(|_| add(centre, scale(UnitSphere.sample(&mut rng), radius + ALTITUDE)))
        .find(|&point| point.into_iter().all(f64::is_finite) && clear(point))
}

/// The caller validates the source pin, charges the export and inserts the returned
/// journal row and its notification in this same managed transaction.
pub(crate) async fn create(
    tx: &impl Executor, _out: &mut Outbox, sde: &Sde, owner: i64, planet: i64, now: i64,
    goods: &BTreeMap<i32, i64>,
) -> Result<Launch, CallError> {
    let expires_at = now.checked_add(LIFETIME).ok_or_else(refused)?;
    let body = sde.map.celestial(planet).filter(|p| p.group_id == Some(i64::from(GROUP_PLANET))).ok_or_else(refused)?;
    let system = body.solar_system_id.ok_or_else(refused)?;
    let centre = [body.x.ok_or_else(refused)?, body.y.ok_or_else(refused)?, body.z.ok_or_else(refused)?];
    let can = sde.types.get(TYPE_LAUNCH_CONTAINER).ok_or_else(refused)?;
    let capacity = can.capacity.filter(|v| v.is_finite() && *v > 0.0).ok_or_else(refused)?;
    let mut used = 0.0;
    if goods.is_empty() { return Err(refused()); }
    for (&kind, &quantity) in goods {
        let unit = sde.planetary.commodities.get(&kind).ok_or_else(refused)?.volume;
        used += unit * quantity as f64;
        if quantity <= 0 || unit <= 0.0 || !used.is_finite() || used > capacity { return Err(refused()); }
    }
    let launch_id = launch::next_id(tx).await.map_err(db_err)?;
    let active = launch::active(tx, system, now).await.map_err(db_err)?;
    let clearance = can.radius.unwrap_or_else(|| f64::from(crate::services::combat::groups_health::wreck::DEBRIS_DEFAULT_RADIUS));
    let position = orbit(launch_id, centre, body.radius.unwrap_or_else(|| f64::from(sde.celestial_radius(body))), |point| {
        sde.map.celestials(system).all(|other| {
            let (Some(x), Some(y), Some(z)) = (other.x, other.y, other.z) else { return true };
            dist(point, [x, y, z]) > f64::from(sde.celestial_radius(other)) + clearance
        }) && active.iter().all(|other| dist(point, [other.x, other.y, other.z]) > clearance + clearance)
    }).ok_or_else(refused)?;
    let item_id = creation::positioned(tx, TYPE_LAUNCH_CONTAINER, owner, system, position).await.map_err(db_err)?;
    loot_rights::insert(tx, item_id, &loot_rights::LootRights {
        owner, corporation: None, fleet: None, abandoned: false,
    }).await.map_err(db_err)?;
    let faction = infinity_social::facwar::membership::resolve_in(tx, owner).await?.faction_id;
    facwar::capture(tx, item_id, faction).await.map_err(db_err)?;
    for (&kind, &quantity) in goods {
        transfers::insert(tx, kind, owner, item_id, 0, quantity).await.map_err(db_err)?;
    }
    persistent_debris::insert(tx, &DebrisMeta {
        root: item_id, source_ship_id: item_id, killmail_id: None, kind: DebrisKind::ResidualCan,
        created_at: now, expires_at,
    }).await.map_err(db_err)?;
    scheduler::schedule(tx, &expiry::job(item_id, expires_at)).await.map_err(db_err)?;
    let [x, y, z] = position;
    Ok(Launch { launch_id, item_id, owner_id: owner, planet_id: planet, solar_system_id: system,
        launch_time: now, expires_at, x, y, z })
}

/// Only after commit. Uses the same ball builder as cold system loading.
pub(crate) async fn publish(world: &Arc<World>, row: &Launch) -> anyhow::Result<()> {
    world.publish_persistent_debris(row.item_id).await
}

fn authorized(row: &Launch, owner: i64, system: i64, now: i64) -> bool {
    row.owner_id == owner && row.solar_system_id == system && now < row.expires_at
}

/// Resolve only an extant physical item, never a journal coordinate on its own.
pub(crate) async fn resolve(ex: &impl Executor, owner: i64, system: i64, id: i64) -> Result<i64, CallError> {
    let row = launch::by_id(ex, id).await.map_err(db_err)?.ok_or_else(refused)?;
    if !authorized(&row, owner, system, filetime_now()) { return Err(refused()); }
    let root = loot_rights::root(ex, row.item_id).await.map_err(db_err)?.ok_or_else(refused)?;
    if root.empty || root.owner_id != owner || root.location_id != system || root.type_id != TYPE_LAUNCH_CONTAINER {
        return Err(refused());
    }
    Ok(row.item_id)
}

/// Additional gate on ordinary inventory access, not a replacement for range checks.
/// Launch cargo moves only outward. Called after locking and rechecking both paths.
pub(crate) async fn check_move(
    tx: &(impl Executor + ?Sized), kind: i32,
    source: &[infinity_storage::dao::items::deliveries::Ancestor],
    destination: &[infinity_storage::dao::items::deliveries::Ancestor],
    owner: i64, system: Option<i64>,
) -> Result<(), CallError> {
    if kind == TYPE_LAUNCH_CONTAINER || destination.iter().any(|row| row.type_id == TYPE_LAUNCH_CONTAINER) {
        return Err(refused());
    }
    if let Some(root) = source.iter().find(|row| row.type_id == TYPE_LAUNCH_CONTAINER) {
        access(tx, root.item_id, owner, system.ok_or_else(refused)?).await?;
    }
    Ok(())
}

pub(crate) async fn access(ex: &(impl Executor + ?Sized), item: i64, owner: i64, system: i64) -> Result<(), CallError> {
    let row = launch::by_item(ex, item).await.map_err(db_err)?.ok_or_else(refused)?;
    if !authorized(&row, owner, system, filetime_now()) { return Err(refused()); }
    Ok(())
}

/// Invoked under the movement transaction's root lock after removing cargo.
/// A true result queues ball removal, never an empty slim update, after commit.
pub(crate) async fn collect<E>(
    tx: &(impl Executor + ?Sized), out: &mut Outbox<E>, item: i64, owner: i64, system: i64,
) -> Result<bool, CallError> {
    let root = loot_rights::root(tx, item).await.map_err(db_err)?.ok_or_else(refused)?;
    if root.type_id != TYPE_LAUNCH_CONTAINER || root.owner_id != owner || root.location_id != system {
        return Err(refused());
    }
    access(tx, item, owner, system).await?;
    if !root.empty { return Ok(false); }
    if !launch::collected(tx, item, filetime_now()).await.map_err(db_err)? { return Err(refused()); }
    scheduler::cancel(tx, &expiry::job_id(item)).await.map_err(db_err)?;
    inventory::delete(tx, item).await.map_err(db_err)?;
    planetary::notify_launches(out, owner);
    Ok(true)
}

#[cfg(all(test, feature = "tests-inventory"))]
mod tests;
