//! Guarded durable adaptation node levels for the client ship adaptation service.
//! Uses game.ship_adaption_nodes; static unlock rules and effects belong to callers.
//! Mutations require the caller's transaction and the existing subject lock.

use crate::{Error, Executor};

#[derive(Debug, PartialEq, Eq)]
pub struct Node {
    pub node_id: i64,
    pub level: i64,
    pub updated_at: i64,
}

impl Node {
    pub(super) fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { node_id: row.get("node_id"), level: row.get("level"), updated_at: row.get("updated_at") }
    }
}

/// Upgrade exactly the expected level, treating an absent row as level zero.
/// The service validates the catalogue ceiling and rolls back costs on false.
pub async fn upgrade(ex: &(impl Executor + ?Sized), character: i64, node: i64, expected_level: i64, at: i64) -> Result<bool, Error> {
    Ok(ex.execute("INSERT INTO game.ship_adaption_nodes (character_id, node_id, level, updated_at)
        SELECT $1, $2, $3::bigint + 1, $4
        WHERE $3::bigint >= 0 AND $3::bigint < 9223372036854775807
          AND ($3::bigint = 0 OR EXISTS (SELECT 1 FROM game.ship_adaption_nodes WHERE character_id = $1 AND node_id = $2 AND level = $3))
        ON CONFLICT (character_id, node_id) DO UPDATE SET level = EXCLUDED.level, updated_at = EXCLUDED.updated_at
        WHERE game.ship_adaption_nodes.level = $3", &[&character, &node, &expected_level, &at]).await? == 1)
}
