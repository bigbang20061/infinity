//! Persistent adaptation chips, node levels, missions and retained content version.
//! Mirrors the client ship adaptation service's durable state in game.ship_adaption_*.
//! The service owns transactions, static unlock rules, event matching and effects.

pub mod chips;
pub mod nodes;
pub mod missions;

use crate::Executor;

#[derive(Debug, PartialEq, Eq)]
pub struct Subject {
    pub revision: i64,
    pub content_namespace: String,
    pub content_version: String,
}

impl Subject {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { revision: row.get("revision"), content_namespace: row.get("content_namespace"), content_version: row.get("content_version") }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Snapshot {
    pub subject: Option<Subject>,
    pub chips: Vec<chips::Chip>,
}

impl Snapshot {
    pub fn revision(&self) -> i64 { self.subject.as_ref().map_or(0, |subject| subject.revision) }
}

/// One statement observes the subject and all balances under one MVCC snapshot.
pub async fn snapshot(ex: &(impl Executor + ?Sized), character: i64) -> Result<Snapshot, crate::Error> {
    let rows = ex.query("SELECT s.revision, s.content_namespace, s.content_version, c.type_id, c.balance FROM (SELECT $1::bigint AS character_id) requested LEFT JOIN game.ship_adaption_characters s ON s.character_id = requested.character_id LEFT JOIN game.ship_adaption_chips c ON c.character_id = s.character_id ORDER BY c.type_id", &[&character]).await?;
    let subject = rows.first().and_then(|row| row.get::<_, Option<i64>>("revision").map(|_| Subject::from_row(row)));
    let chips = rows.iter().filter_map(|row| row.get::<_, Option<i32>>("type_id").map(|_| chips::Chip::from_row(row))).collect();
    Ok(Snapshot { subject, chips })
}

/// A single coherent subject view, retaining the existing chip snapshot API.
#[derive(Debug, PartialEq, Eq)]
pub struct FullSnapshot {
    pub ledger: Snapshot,
    pub nodes: Vec<nodes::Node>,
    pub missions: Vec<missions::Mission>,
    pub tasks: Vec<missions::Task>,
    pub intervals: Vec<missions::Interval>,
}

/// UNION rows avoid a chip/node/mission Cartesian product under one MVCC snapshot.
pub async fn full_snapshot(ex: &(impl Executor + ?Sized), character: i64) -> Result<FullSnapshot, crate::Error> {
    let rows = ex.query("SELECT 0 AS kind, revision, content_namespace, content_version,
            NULL::integer AS type_id, NULL::bigint AS balance, NULL::bigint AS node_id,
            NULL::bigint AS level, NULL::bigint AS progress, NULL::boolean AS active,
            NULL::boolean AS completed, NULL::bigint AS updated_at, NULL::bigint AS generation,
            NULL::text AS carry, NULL::bigint AS started_at, NULL::bigint AS ended_at, NULL::bigint AS interval_id
        FROM game.ship_adaption_characters WHERE character_id = $1
        UNION ALL SELECT 1, NULL, NULL, NULL, type_id, balance, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL
            FROM game.ship_adaption_chips WHERE character_id = $1
        UNION ALL SELECT 2, NULL, NULL, NULL, NULL, NULL, node_id, level, NULL, NULL, NULL, updated_at, NULL, NULL, NULL, NULL, NULL
            FROM game.ship_adaption_nodes WHERE character_id = $1
        UNION ALL SELECT 3, NULL, NULL, task_version, NULL, NULL, node_id, NULL, progress, active, completed, updated_at, generation, carry::text, NULL, NULL, NULL
            FROM game.ship_adaption_missions WHERE character_id = $1
        UNION ALL SELECT 4, NULL, NULL, NULL, NULL, NULL, node_id, NULL, NULL, NULL, NULL, NULL, generation, NULL, started_at, ended_at, interval_id
            FROM game.ship_adaption_intervals WHERE character_id = $1
        ORDER BY kind, type_id, node_id, started_at, interval_id", &[&character]).await?;
    let mut result = FullSnapshot {
        ledger: Snapshot { subject: None, chips: Vec::new() },
        nodes: Vec::new(),
        missions: Vec::new(),
        tasks: Vec::new(),
        intervals: Vec::new(),
    };
    for row in &rows {
        match row.get::<_, i32>("kind") {
            0 => result.ledger.subject = Some(Subject::from_row(row)),
            1 => result.ledger.chips.push(chips::Chip::from_row(row)),
            2 => result.nodes.push(nodes::Node::from_row(row)),
            3 => {
                result.missions.push(missions::Mission::from_row(row));
                result.tasks.push(missions::Task::from_row(row)?);
            }
            4 => result.intervals.push(missions::Interval::from_row(row)),
            _ => unreachable!("snapshot kind is defined by the statement"),
        }
    }
    Ok(result)
}

/// Call inside the caller's transaction, after locking character authority.
pub async fn lock_subject(ex: &(impl Executor + ?Sized), character: i64, version: &str) -> Result<Subject, crate::Error> {
    ex.execute("INSERT INTO game.ship_adaption_characters (character_id, content_namespace, content_version) VALUES ($1, 'ship_adaption', $2) ON CONFLICT (character_id) DO NOTHING", &[&character, &version]).await?;
    let row = ex.query_one("SELECT revision, content_namespace, content_version FROM game.ship_adaption_characters WHERE character_id = $1 FOR UPDATE", &[&character]).await?;
    Ok(Subject::from_row(&row))
}

/// The caller must reject a stale expected revision and roll back on a miss.
pub async fn advance(ex: &(impl Executor + ?Sized), character: i64, expected: i64, version: &str) -> Result<bool, crate::Error> {
    Ok(ex.execute("UPDATE game.ship_adaption_characters SET revision = revision + 1, content_version = $3 WHERE character_id = $1 AND revision = $2 AND revision < 9223372036854775807", &[&character, &expected, &version]).await? == 1)
}


#[cfg(test)] mod tests;
