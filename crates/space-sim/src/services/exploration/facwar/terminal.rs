//! Transaction boundaries for FW identity changes, rewards and hub flips.
//! Uses the existing exploration ledger, ordinary outbox and snapshot batch;
//! there is no periodic SQL worker or second completion authority.
use super::*;
use crate::services::facwar::complexes as core;

pub(super) fn scene_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    &LOCK
}

pub(crate) async fn refresh(db: &Db, world: &Arc<World>, system: i64, rebuild_hub: bool) -> Result<(), CallError> {
    let _scene = scene_lock().lock().await;
    refresh_locked(db, world, system, rebuild_hub).await
}

pub(super) async fn refresh_locked(db: &Db, world: &Arc<World>, system: i64, rebuild_hub: bool) -> Result<(), CallError> {
    let definitions = policy(None)?;
    let captures = world.with(system, |s| s.facwar_checkpoint()).await.unwrap_or_default();
    let definitions_tx = definitions.clone();
    let sde = world.sde().clone();
    let (rows, sites, hub, owner, next_respawn) = db.transaction(|tx, _: &mut Outbox<()>| {
        let (definitions, sde, captures) = (definitions_tx.clone(), sde.clone(), captures.clone());
        Box::pin(async move {
            let first = sde.facwar.warzones().flat_map(|zone| zone.systems.iter()).min().copied().ok_or_else(|| invalid("empty warzone"))?;
            infinity_storage::dao::facwar::systems::lock(tx, first).await.map_err(db_err)?;
            infinity_storage::dao::facwar::systems::lock(tx, system).await.map_err(db_err)?;
            crate::space::facwar::persist(tx, &captures).await.map_err(db_err)?;
            let rows = core::ensure_in(tx, &sde, &definitions, system, filetime_now()).await?;
            let sites = materialize(tx, &sde, &rows).await?;
            let hub = rows::load_hub(tx, system).await.map_err(db_err)?;
            let owner = infinity_storage::dao::facwar::systems::get(tx, system).await.map_err(db_err)?.ok_or_else(|| invalid("missing occupation"))?;
            let now = filetime_now();
            let next_respawn = rows::load(tx, system).await.map_err(db_err)?.into_iter()
                .filter(|site| site.owner_id == owner.occupier_id && matches!(site.terminal, Some(rows::Terminal::Captured | rows::Terminal::Defended)))
                .filter_map(|site| site.terminal_at.map(|at| at + infinity_core::time::filetime_ticks_from_seconds(site.respawn_seconds)))
                .filter(|due| *due > now).min();
            Ok::<_, CallError>((rows, sites, hub, owner, next_respawn))
        })
    }, |result, _| std::future::ready(Ok(result))).await?;
    world.with(system, move |s| s.facwar_acknowledge(&captures)).await;
    scene::publish(db, world, system, rows, sites, hub, owner, definitions, rebuild_hub).await?;
    if let Some(due) = next_respawn { schedule_refresh(db, world, system, due); }
    Ok(())
}

pub(crate) async fn complete(db: &Db, world: &Arc<World>, definitions: Arc<Definitions>, input: core::Completion) -> Result<(), CallError> {
    let sde = world.sde().clone();
    let _market = infinity_economy::market::lock().await;
    let _scene = scene_lock().lock().await;
    let completed = db.transaction(|tx, outbox: &mut Outbox<()>| {
        let (definitions, input, sde) = (definitions.clone(), input.clone(), sde.clone());
        Box::pin(async move {
            let effect = core::complete_in(tx, outbox, &sde, &definitions, &input).await?;
            if effect.is_some() { delete_site(tx, input.site_id).await?; }
            Ok::<_, CallError>(effect)
        })
    }, |effect, outbox| async move {
        for effect in outbox.into_entries() { if let Effect::Notification(notification) = effect { notification.dispatch(world, None)?; } }
        if let Some(effect) = effect {
            let result = (effect.site.system_id, effect.site.site_id, effect.respawn_at);
            core::publish(world, effect);
            Ok(Some(result))
        } else { Ok(None) }
    }).await?;
    drop(_market);
    if let Some((system, site, respawn_at)) = completed {
        let removed = state().sites.remove(&site);
        world.with(system, move |s| s.facwar_remove(site)).await;
        if let Some(site) = removed { scanning::broadcast_sites(world, system, &[], &[site]).await; }
        schedule_refresh(db, world, system, respawn_at);
    }
    Ok(())
}

fn schedule_refresh(_db: &Db, world: &Arc<World>, system: i64, due: i64) {
    world.post(system, move |s| {
        s.facwar_state.refresh_at = Some(s.facwar_state.refresh_at.map_or(due, |old| old.min(due)));
    });
}

pub(crate) async fn capture_hub(db: &Db, world: &Arc<World>, definitions: Arc<Definitions>, input: core::HubCapture) -> Result<(), CallError> {
    let scene_guard = scene_lock().lock().await;
    let system = input.system_id;
    let sde = world.sde().clone();
    let changed = db.transaction(|tx, _: &mut Outbox<()>| {
        let (definitions, input, sde) = (definitions.clone(), input.clone(), sde.clone());
        Box::pin(async move {
            let effect = core::flip_in(tx, &sde, &definitions, &input).await?;
            if let Some(effect) = effect {
                for site in &effect.withdrawn { delete_site(tx, *site).await?; }
                let sites = materialize(tx, &sde, &effect.sites).await?;
                let hub = rows::load_hub(tx, system).await.map_err(db_err)?;
                let owner = infinity_storage::dao::facwar::systems::get(tx, system).await.map_err(db_err)?.ok_or_else(|| invalid("missing flipped occupation"))?;
                Ok::<_, CallError>(Some((effect, sites, hub, owner)))
            } else { Ok(None) }
        })
    }, |effect, _| std::future::ready(Ok(effect))).await?;
    if let Some((effect, sites, hub, owner)) = changed {
        crate::services::facwar::operations::publish(world, world.sde(), effect.update);
        scene::publish(db, world, system, effect.sites, sites, hub, owner, definitions, true).await?;
        drop(scene_guard);
        for other in world.sde().facwar.warzones().flat_map(|zone| zone.systems.iter()).copied().filter(|id| *id != system) {
            if world.with(other, |s| s.facwar_loaded()).await == Some(true) { refresh(db, world, other, false).await?; }
        }
    } else {
        world.with(system, |s| { if let Some(hub) = s.facwar_state.hub.as_mut() { hub.pending = false; } }).await;
    }
    Ok(())
}

