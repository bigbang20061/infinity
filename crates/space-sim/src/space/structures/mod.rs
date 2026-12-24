//! Upwell scenes for structures/deployment.py and remote/michelle.py.
//! game.structures and packaged game.items are the only durable sources.
//! Jobs own transitions; there is no tick polling or local damage simulation.

mod placement;
mod projection;
#[cfg(all(test, feature = "tests-space"))]
mod tests;

use super::{Ball, System, World, system::observers::BallToken};
use anyhow::{Context, Result, ensure};
use infinity_storage::dao::structures::state::{self, Structure};
use std::{collections::HashMap, sync::{Arc, Weak}};
use tokio::sync::OwnedMutexGuard;

#[derive(Default)]
pub(super) struct Scene {
    resident: HashMap<i64, Resident>,
    removed: HashMap<i64, i64>,
    writer: Weak<()>,
}

struct Resident {
    token: BallToken,
    expected: Ball,
    // None denotes a package restored without an active lifecycle row.
    version: Option<(i64, i64)>,
    packaged: bool,
}

pub(crate) struct Guard<'a> {
    world: &'a World,
    system: i64,
    _writer: Arc<()>,
    _gate: OwnedMutexGuard<()>,
}

impl World {
    /// Acquire before the transaction; keep through actor publication. A weak
    /// lease blocks unload but vanishes on rollback or cancellation as well.
    pub(crate) async fn lock_structures(&self, system: i64) -> Guard<'_> {
        let gate = self.starbase_gates.enter(system).await;
        let writer = Arc::new(());
        let lease = Arc::downgrade(&writer);
        let _ = self.with(system, move |s| s.structures.writer = lease).await;
        Guard { world: self, system, _writer: writer, _gate: gate }
    }
}

impl Guard<'_> {
    pub(crate) async fn publish(&self, row: Structure, packaged: bool) -> Result<()> {
        ensure!(row.solar_system_id == self.system, "wrong structure system");
        let ty = self.world.sde.structures.get(i32::try_from(row.type_id)?)
            .context("unsupported structure")?;
        let ball = projection::ball(&row, packaged, ty.radius, ty.mass)?;
        let version = (row.created_at, row.revision);
        self.world.with(self.system, move |s| s.install_structure(ball, Some(version), packaged))
            .await.unwrap_or(Ok(()))
    }

    pub(crate) async fn scooped(&self, item: i64) -> Result<()> {
        self.world.with(self.system, move |s| s.remove_package(item)).await.unwrap_or(Ok(()))
    }
}

/// loading.rs holds the same starbase gate until the actor is visible.
pub(super) async fn restore(world: &World, system: &mut System) -> Result<()> {
    let id = system.system_id();
    for row in state::by_system(&world.db, id).await? {
        ensure!(!system.contains(row.structure_id), "duplicate structure identity");
        let ty = world.sde.structures.get(i32::try_from(row.type_id)?).context("unsupported structure")?;
        let ball = projection::ball(&row, false, ty.radius, ty.mass)?;
        system.install_structure(ball, Some((row.created_at, row.revision)), false)?;
    }
    for item in state::packages_by_system(&world.db, id).await? {
        let Some(ty) = world.sde.structures.get(item.type_id) else { continue };
        ensure!(!system.contains(item.item_id), "duplicate package identity");
        system.install_structure(projection::package(item, ty.radius, ty.mass), None, true)?;
    }
    Ok(())
}
