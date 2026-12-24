//! Immutable militia identity of positioned loot roots, mirroring the client's
//! slim `warFactionID`. `game.fw_root_factions` captures neutral roots too;
//! replacement roots copy history, never the owner's current enrollment.
//! Transactions, birth authority and scene publication belong to callers.
use crate::{Error, Executor};

/// Capture a root exactly once, including an explicitly neutral snapshot.
pub async fn capture(ex: &(impl Executor + ?Sized), root: i64, faction: Option<i64>) -> Result<(), Error> {
    ex.execute("INSERT INTO game.fw_root_factions (root_item_id, war_faction_id) VALUES ($1,$2) ON CONFLICT (root_item_id) DO NOTHING", &[&root, &faction]).await?;
    Ok(())
}

/// Preserve the exact old snapshot; legacy roots without one remain neutral.
pub async fn copy_root(ex: &(impl Executor + ?Sized), old: i64, new: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.fw_root_factions (root_item_id, war_faction_id) VALUES ($2,(SELECT war_faction_id FROM game.fw_root_factions WHERE root_item_id=$1)) ON CONFLICT (root_item_id) DO NOTHING", &[&old, &new]).await?;
    Ok(())
}
