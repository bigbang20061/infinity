//! Startup warzone loader for factionwarfare occupation consumers.
//! Native catalogues are validated against the already loaded map once.
//! Dynamic occupation is seeded separately without overwriting saved state.
use crate::db::Db;
use infinity_sde::{facwar::Definitions, map::Map};
pub(super) async fn load(db: &Db, map: &Map) -> anyhow::Result<Definitions> {
    let (zones, factions) = infinity_storage::dao::sde::facwar::load(db).await?;
    Definitions::from_rows(zones, factions, map)
}
