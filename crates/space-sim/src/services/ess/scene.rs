//! Cold ESS scene preparation for the single World loader.
//! Mirrors the initial ESS beacon/gate/inner-bank scene using retained content
//! and game.ess_systems identities. It never starts another system or creates items.
use crate::space::{World, ess::Prepared};
use infinity_service::call::{CallError, db_err};
use infinity_storage::dao::ess::systems;

pub(crate) async fn prepare(world: &World, system: i64) -> Result<Option<Prepared>, CallError> {
    if world.sde().ess.systems().binary_search(&system).is_err() { return Ok(None); }
    let pin = super::content::prepare()?;
    let policy = super::content::rules(&pin)?;
    let row = world.db().transaction(|tx, _: &mut ()| Box::pin(async move {
        systems::lock(tx, system).await.map_err(db_err)?.ok_or_else(super::authority::refused)?;
        let mut row = systems::ensure_companions(tx, system).await.map_err(db_err)?.ok_or_else(super::authority::refused)?;
        let now = infinity_core::time::filetime_now();
        if super::reserve_jobs::advance_empty(&mut row, now) {
            if !systems::save(tx, &row).await.map_err(db_err)? { return Err(super::authority::refused()); }
            row.revision += 1;
            super::timers::schedule_in(tx, &row).await?;
        }
        Ok(row)
    }), |row, ()| async move { Ok(row) }).await?;
    super::reserve::publish_index(&row);
    let outer = crate::space::ess::scene_origin(world.sde(), system, policy.outer_offset_m, policy.inner_offset_m)?;
    Prepared::new(world.sde(), row, policy, outer).map(Some)
}
