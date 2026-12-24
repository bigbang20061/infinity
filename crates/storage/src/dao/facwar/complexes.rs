//! Durable faction-warfare instance identity, checkpoints and guarded terminals.
//! Mirrors the capture presentation in inSpaceBracket.py using game.fw_complexes.
//! Static layouts remain retained content; this DAO does not simulate time or settle rewards.
use crate::{Error, Executor};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal { Captured, Defended, Withdrawn }
impl Terminal {
    pub fn as_str(self) -> &'static str {
        match self { Self::Captured => "captured", Self::Defended => "defended", Self::Withdrawn => "withdrawn" }
    }
}
#[derive(Clone, Debug)]
pub struct Site {
    pub site_id: i64, pub system_id: i64, pub dungeon_id: i64, pub content_version: String,
    pub owner_id: i64, pub slot: i64, pub generation: i64, pub progress_ms: i64,
    pub npc_remaining: i64, pub npc_dead_slots: Vec<i64>, pub npc_respawn_at: Option<i64>, pub created_at: i64,
    pub expires_at: i64, pub respawn_seconds: i64,
    pub touched_at: Option<i64>, pub terminal: Option<Terminal>, pub terminal_at: Option<i64>,
}
impl Site {
    fn from_row(r: &tokio_postgres::Row) -> Self {
        let terminal: Option<&str> = r.get("terminal");
        Self { site_id:r.get("site_id"), system_id:r.get("system_id"), dungeon_id:r.get("dungeon_id"),
            content_version:r.get("content_version"), owner_id:r.get("owner_id"), slot:r.get("slot"),
            generation:r.get("generation"), progress_ms:r.get("progress_ms"), npc_remaining:r.get("npc_remaining"),
            npc_dead_slots:r.get("npc_dead_slots"), npc_respawn_at:r.get("npc_respawn_at"), created_at:r.get("created_at"), touched_at:r.get("touched_at"),
            expires_at:r.get("expires_at"), respawn_seconds:r.get("respawn_seconds"),
            terminal:terminal.map(|v| match v { "captured" => Terminal::Captured, "defended" => Terminal::Defended, _ => Terminal::Withdrawn }),
            terminal_at:r.get("terminal_at") }
    }
}
const COLUMNS: &str = "site_id,system_id,dungeon_id,content_version,owner_id,slot,generation,progress_ms,npc_remaining,npc_dead_slots,npc_respawn_at,created_at,expires_at,respawn_seconds,touched_at,terminal,terminal_at";
/// Only the latest generation per quota slot is needed for cold recovery and
/// replacement. Older terminals remain addressable by get/lock for deduplication.
pub async fn load(ex: &(impl Executor + ?Sized), system: i64) -> Result<Vec<Site>, Error> {
    Ok(ex.query(&format!("SELECT {COLUMNS} FROM (SELECT DISTINCT ON (slot) {COLUMNS} FROM game.fw_complexes WHERE system_id=$1 ORDER BY slot,generation DESC) latest ORDER BY site_id"), &[&system]).await?.iter().map(Site::from_row).collect())
}
pub async fn get(ex: &(impl Executor + ?Sized), site: i64) -> Result<Option<Site>, Error> {
    Ok(ex.query_opt(&format!("SELECT {COLUMNS} FROM game.fw_complexes WHERE site_id=$1"), &[&site]).await?.as_ref().map(Site::from_row))
}
pub async fn lock(ex: &(impl Executor + ?Sized), site: i64) -> Result<Option<Site>, Error> {
    Ok(ex.query_opt(&format!("SELECT {COLUMNS} FROM game.fw_complexes WHERE site_id=$1 FOR UPDATE"), &[&site]).await?.as_ref().map(Site::from_row))
}
pub async fn insert(ex: &(impl Executor + ?Sized), site: &Site) -> Result<(), Error> {
    ex.execute("INSERT INTO game.fw_complexes(site_id,system_id,dungeon_id,content_version,owner_id,slot,generation,progress_ms,npc_remaining,npc_respawn_at,created_at,touched_at,npc_dead_slots,expires_at,respawn_seconds) VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)", &[&site.site_id,&site.system_id,&site.dungeon_id,&site.content_version,&site.owner_id,&site.slot,&site.generation,&site.progress_ms,&site.npc_remaining,&site.npc_respawn_at,&site.created_at,&site.touched_at,&site.npc_dead_slots,&site.expires_at,&site.respawn_seconds]).await?;
    Ok(())
}
#[derive(Clone)]
pub struct Checkpoint {
    pub site_id: i64, pub progress_ms: i64, pub npc_remaining: i64, pub npc_dead_slots: Vec<i64>,
    pub npc_respawn_at: Option<i64>, pub touched_at: Option<i64>,
}
/// Called only by the existing checkpoint/boundary transaction, never each tick.
pub async fn checkpoint(ex: &(impl Executor + ?Sized), state: &Checkpoint) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.fw_complexes SET progress_ms=$2,npc_remaining=$3,npc_respawn_at=$4,touched_at=COALESCE(touched_at,$5),npc_dead_slots=$6 WHERE site_id=$1 AND terminal IS NULL", &[&state.site_id,&state.progress_ms,&state.npc_remaining,&state.npc_respawn_at,&state.touched_at,&state.npc_dead_slots]).await? == 1)
}
/// The unique reward fence; all LP, VP, statistics and events share this transaction.
pub async fn finish(ex: &(impl Executor + ?Sized), site: i64, terminal: Terminal, progress: i64, at: i64) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.fw_complexes SET terminal=$2,terminal_at=$3,progress_ms=$4 WHERE site_id=$1 AND terminal IS NULL", &[&site,&terminal.as_str(),&at,&progress]).await? == 1)
}

/// Stable scene identity, allocated once from the existing item ID domain.
pub async fn ensure_hub(ex: &(impl Executor + ?Sized), system: i64) -> Result<i64, Error> {
    ex.execute("INSERT INTO game.fw_hubs(system_id) VALUES($1) ON CONFLICT(system_id) DO NOTHING", &[&system]).await?;
    Ok(ex.query_one("SELECT item_id FROM game.fw_hubs WHERE system_id=$1", &[&system]).await?.get("item_id"))
}

#[derive(Clone, Debug)]
pub struct Hub { pub item_id: i64, pub health: [f64; 3], pub generation: i64 }
/// Load once at the actor boundary, preserving damage across cold restarts.
pub async fn load_hub(ex: &(impl Executor + ?Sized), system: i64) -> Result<Hub, Error> {
    ensure_hub(ex, system).await?;
    let row = ex.query_one("SELECT item_id,shield_fraction,armor_fraction,hull_fraction,generation FROM game.fw_hubs WHERE system_id=$1", &[&system]).await?;
    Ok(Hub { item_id: row.get("item_id"), health: [row.get("shield_fraction"), row.get("armor_fraction"), row.get("hull_fraction")], generation: row.get("generation") })
}
/// A pre-flip checkpoint must never overwrite the repaired new owner's hub.
pub async fn checkpoint_hub(ex: &(impl Executor + ?Sized), item: i64, expected_generation: i64, health: [f64; 3]) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.fw_hubs SET shield_fraction=$3,armor_fraction=$4,hull_fraction=$5 WHERE item_id=$1 AND generation=$2", &[&item,&expected_generation,&health[0],&health[1],&health[2]]).await? == 1)
}
pub async fn repair_hub(ex: &(impl Executor + ?Sized), system: i64) -> Result<(), Error> {
    ensure_hub(ex, system).await?;
    ex.execute("UPDATE game.fw_hubs SET shield_fraction=1,armor_fraction=1,hull_fraction=1,generation=generation+1 WHERE system_id=$1", &[&system]).await?;
    Ok(())
}
