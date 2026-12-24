//! Durable wormhole connection cooldowns for exploration's jump checkpoint.
//! The client jumpPolarization component reads a FILETIME deadline; services
//! supply its duration in seconds. Uses `game.wormhole_polarizations` and
//! `game.exploration_sites`; no timers, transactions or wire values live here.
use crate::{Error, Executor};
use tokio_postgres::Row;

struct Deadline { expires_at: i64 }
impl Deadline {
    fn from_row(row: &Row) -> Self { Self { expires_at: row.get("expires_at") } }
}

/// The caller holds both endpoint locks through the location/mass transaction.
pub async fn active(ex: &(impl Executor + ?Sized), character: i64, connection: i64, now: i64) -> Result<Option<i64>, Error> {
    Ok(ex.query_opt("SELECT expires_at FROM game.wormhole_polarizations
        WHERE character_id = $1 AND connection_id = $2 AND expires_at > $3",
        &[&character, &connection, &now]).await?.as_ref().map(|row| Deadline::from_row(row).expires_at))
}

/// Endpoint identity is durable, so querying needs no process-local site load.
pub async fn for_endpoint(ex: &(impl Executor + ?Sized), character: i64, endpoint: i64, now: i64) -> Result<Option<i64>, Error> {
    Ok(ex.query_opt("SELECT p.expires_at FROM game.wormhole_polarizations p
        JOIN game.exploration_sites s ON p.connection_id = LEAST(s.site_id, s.wh_other)
        WHERE p.character_id = $1 AND s.site_id = $2 AND s.wh_type IS NOT NULL AND p.expires_at > $3",
        &[&character, &endpoint, &now]).await?.as_ref().map(|row| Deadline::from_row(row).expires_at))
}

/// Never overwrite an active cooldown, including a concurrent writer's deadline.
pub async fn record(ex: &(impl Executor + ?Sized), character: i64, connection: i64, now: i64, expires_at: i64) -> Result<bool, Error> {
    Ok(ex.execute("INSERT INTO game.wormhole_polarizations (character_id, connection_id, expires_at)
        VALUES ($1, $2, $4) ON CONFLICT (character_id, connection_id) DO UPDATE
        SET expires_at = EXCLUDED.expires_at WHERE game.wormhole_polarizations.expires_at <= $3",
        &[&character, &connection, &now, &expires_at]).await? == 1)
}

/// Lazy per-pilot cleanup uses the primary key prefix, not recurring database work.
pub async fn prune(ex: &(impl Executor + ?Sized), character: i64, now: i64) -> Result<(), Error> {
    ex.execute("DELETE FROM game.wormhole_polarizations WHERE character_id = $1 AND expires_at <= $2",
        &[&character, &now]).await?;
    Ok(())
}
