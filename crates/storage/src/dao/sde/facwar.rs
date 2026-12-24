//! Startup-only native warzone and militia corporation rows.
//! Mirrors warzonespositiondata and factions storage; never used by requests.
use crate::{Error, Executor};
pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<(Vec<String>, Vec<String>), Error> {
    let zones = ex.query("SELECT data::text AS data FROM sde_native.warzonespositiondata ORDER BY row_no", &[]).await?.iter().map(|r| r.get("data")).collect();
    let factions = ex.query("SELECT data::text AS data FROM sde_native.factions ORDER BY row_no", &[]).await?.iter().map(|r| r.get("data")).collect();
    Ok((zones, factions))
}
