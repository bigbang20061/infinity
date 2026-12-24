//! One-off ESS ship admission on the existing loaded-hold and structure fences.
//! Bank RPCs and terminal workers share this boundary. Actor membership and fit
//! supply cargo authority; game items are settled only by the owning transaction.
use std::{collections::BTreeMap, sync::Arc};
use crate::{space::{World, access::{AccessGuard, Target}, ship_locks::ShipGuards}, services::{combat::loaded::LoadedHolds, inventory::hold_storage::HoldCapacity}};
use infinity_core::consts::FLAG_CARGO;
use infinity_service::call::{CallError, notify_error};
use infinity_storage::dao::ess::systems::Row;

pub(super) fn refused() -> CallError { notify_error(infinity_core::messages::ess::UNAVAILABLE) }

pub(super) struct Business {
    pub holds: LoadedHolds,
    pub cargo: BTreeMap<i64, HoldCapacity>,
    _market: infinity_economy::market::economy_lock::Guard,
    _ships: ShipGuards,
    _access: Vec<AccessGuard>,
}

impl Business {
    pub async fn begin(world: &Arc<World>, row: &Row, pilots: &[(i64, i64)]) -> Result<Self, CallError> {
        let system = row.solar_system_id;
        let pairs: Vec<_> = pilots.iter().map(|(_, ship)| (system, *ship)).collect();
        let armed = LoadedHolds::arm(world, &pairs, refused()).await?;
        let market = infinity_economy::market::lock().await;
        let ships = world.lock_ships(&pilots.iter().map(|(_, ship)| *ship).collect::<Vec<_>>()).await;
        let holds = LoadedHolds::lock(world, armed, refused()).await?;
        let pin = super::content::prepare()?;
        let ess_type = i32::try_from(super::content::rules(&pin)?.ess_type_id).map_err(|_| refused())?;
        let range = world.sde().space_components.ess(ess_type).ok_or_else(refused)?.link_range_m;
        let mut access = Vec::with_capacity(pilots.len());
        let mut cargo = BTreeMap::new();
        for &(character, ship) in pilots {
            access.push(world.reserve_structure_access(system, Target::Ess(row.ess_item_id), character, ship, range).await?);
            let membership = holds.membership(ship).ok_or_else(refused)?;
            let capacity = world.with(system, move |s| {
                if s.combat_membership_generation(ship) != Some(membership) { return Err(refused()); }
                s.with_combat_fit(ship, |fit, _, _| HoldCapacity::capture(fit, FLAG_CARGO)).ok_or_else(refused)?
            }).await.ok_or_else(refused)??;
            cargo.insert(ship, capacity);
        }
        Ok(Self { holds, cargo, _market: market, _ships: ships, _access: access })
    }
}
