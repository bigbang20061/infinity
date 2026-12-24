//! Militia runtime routing and shared durable occupation authority.
//! Mirrors facWarMgr, fwCharacterEnlistmentMgr and factionwarfare state classes.
//! Uses game.fw_* and retained complex policy for capture and hub settlement; donations remain unsupported.
use crate::{client::Client, db::Db};
use infinity_service::call::{Call, CallResult};
use infinity_sde::Sde;
pub(crate) mod deadlines;
pub(crate) mod complexes;
mod enlistment;
mod fac_war_mgr;
pub(crate) mod occupation;
pub mod operations;

pub async fn seed(db: &Db, sde: &Sde) -> anyhow::Result<()> {
    let rows = sde.facwar.warzones().flat_map(|z| z.systems.iter()).map(|&system_id| {
        let occupier_id = sde.map.system(system_id).and_then(|s| s.faction_id).ok_or_else(|| anyhow::anyhow!("missing initial militia occupier {system_id}"))?;
        Ok(infinity_storage::dao::facwar::systems::System { system_id, occupier_id, vp_score: 0, vp_threshold: occupation::VICTORY_THRESHOLD, date_taken: None, system_lp: 0 })
    }).collect::<anyhow::Result<Vec<_>>>()?;
    infinity_storage::dao::facwar::systems::seed(db, &rows).await?;
    Ok(())
}
pub async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if let Some(r) = enlistment::dispatch(c, call).await { return Some(r); }
    fac_war_mgr::dispatch(c, call).await
}
