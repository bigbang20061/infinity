//! Faction-warfare exploration adapter: persistent scanner identities, actual
//! warp arrivals and real NPC groups. Client scanSvc and keeper use the ordinary
//! exploration/warp contracts. Immutable fw_complexes definitions are separate
//! from ordinary exploration dungeon packages; no synthetic combat completion
//! or offline capture is supported.
use super::*;
use crate::lua::content::fw_complexes::{Definitions, Variant};
use infinity_storage::dao::facwar::complexes as rows;

mod scene;
mod terminal;
mod gates;
pub(crate) use gates::activate_gate;
pub(crate) use terminal::{complete, capture_hub, refresh};
pub(super) use scene::{arrive, arrival_callback, landing_position};
pub(crate) use scene::respawn_npcs;

pub(super) fn owns(site: &Site) -> bool {
    site.dungeon_id.is_some_and(|id| policy(site.content_version.as_deref())
        .is_ok_and(|definitions| definitions.site(id).is_some()))
}

fn policy(version: Option<&str>) -> Result<Arc<Definitions>, CallError> {
    let pin = match version {
        Some(version) => crate::lua::retained_content(crate::lua::content::fw_complexes::NAMESPACE, version)?,
        None => crate::lua::content_policy(crate::lua::content::fw_complexes::NAMESPACE)?,
    };
    pin.fw_complexes().cloned().ok_or_else(|| invalid("FW package domain"))
}
fn invalid(detail: impl std::fmt::Display) -> CallError { CallError::Internal(anyhow::anyhow!("FW scene: {detail}")) }

/// Called inside ensure/flip's existing transaction, before identity publication.
async fn materialize(ex: &(impl Executor + ?Sized), sde: &Sde, rows: &[rows::Site]) -> Result<Vec<Site>, CallError> {
    let Some(first) = rows.first() else { return Ok(Vec::new()) };
    let mut stored: Vec<_> = infinity_storage::dao::exploration::sites(ex, first.system_id).await.map_err(db_err)?
        .into_iter().map(site_from_row).collect();
    let live: HashSet<_> = rows.iter().filter(|row| row.terminal.is_none()).map(|row| row.site_id).collect();
    for site in stored.iter().filter(|site| owns(site) && !live.contains(&site.id)) { delete_site(ex, site.id).await?; }
    let mut taken = stored.iter().map(|s| s.target.clone()).collect();
    let mut active = Vec::new();
    for row in rows.iter().filter(|row| row.terminal.is_none()) {
        if let Some(site) = stored.iter().find(|site| site.id == row.site_id) { active.push(site.clone()); continue; }
        let definitions = policy(Some(&row.content_version))?;
        let definition = definitions.site(row.dungeon_id).ok_or_else(|| invalid("retained site definition"))?;
        let mut site = generation::new_site(row.site_id, row.system_id,
            scene::position(sde, row.system_id, row.slot, &definitions), Kind::Anomaly, STRENGTH_ALL, 1.0, &mut taken);
        site.dungeon_id = Some(row.dungeon_id);
        site.name_id = sde.dungeons.get(row.dungeon_id).and_then(|d| d.name_id);
        site.archetype = Some(definition.archetype);
        site.faction = Some(row.owner_id);
        site.content_version = Some(row.content_version.clone());
        save_site(ex, &site).await?;
        stored.push(site.clone());
        active.push(site);
    }
    Ok(active)
}

/// Lazy allocation never keeps all warzone actors resident. Actor state is the
/// loaded flag, not the process scanner cache (which outlives cold unloads).
pub(crate) async fn ensure_loaded(db: &Db, world: &Arc<World>, system: i64) -> Result<(), CallError> {
    if world.sde().facwar.warzone(system).is_none() { return Ok(()); }
    if world.with(system, |s| s.facwar_loaded()).await == Some(true) { return Ok(()); }
    let _scene = terminal::scene_lock().lock().await;
    if world.with(system, |s| s.facwar_loaded()).await == Some(true) { return Ok(()); }
    terminal::refresh_locked(db, world, system, false).await
}

#[cfg(all(test, feature = "tests-content", feature = "tests-combat"))]
pub(in crate::services) mod tests;
