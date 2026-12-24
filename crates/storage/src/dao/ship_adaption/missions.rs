//! Durable assignment and progress statements for the client ship adaptation service.
//! Uses game.ship_adaption_missions and its assignment/accepted-occurrence history.
//! Event matching, QA authorization and unlock policy belong to callers. All
//! mutations require their subject-locked transaction and subject revision advance.

use crate::{Error, Executor};
use infinity_core::binary_amount::{BinaryAmount, validate_remainder};

#[derive(Debug, PartialEq, Eq)]
pub struct Mission {
    pub node_id: i64,
    pub progress: i64,
    pub active: bool,
    pub completed: bool,
    pub updated_at: i64,
}

impl Mission {
    pub(super) fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { node_id: row.get("node_id"), progress: row.get("progress"), active: row.get("active"), completed: row.get("completed"), updated_at: row.get("updated_at") }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Progress {
    pub mission: Mission,
    pub added: i64,
}

impl Progress {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { mission: Mission::from_row(row), added: row.get("added") }
    }
}

/// Switch the sole active assignment without resetting progress, carry or policy.
/// First assignment pins the subject's retained version; same-node assignment
/// leaves the open interval unchanged. All statements share the subject lock.
pub async fn assign(ex: &(impl Executor + ?Sized), character: i64, node: i64, at: i64) -> Result<Option<Mission>, Error> {
    let target = ensure_inactive(ex, character, node, at).await?;
    if target.completed { return Ok(None); }
    ex.execute("WITH closed AS (
            UPDATE game.ship_adaption_intervals SET ended_at = $3
            WHERE character_id = $1 AND node_id <> $2 AND ended_at IS NULL
        )
        UPDATE game.ship_adaption_missions SET active = false, updated_at = $3
        WHERE character_id = $1 AND node_id <> $2 AND active", &[&character, &node, &at]).await?;
    Ok(ex.query_opt("WITH activated AS (
            UPDATE game.ship_adaption_missions SET active = true, updated_at = $3
            WHERE character_id = $1 AND node_id = $2 AND NOT completed
            RETURNING character_id, node_id, generation, progress, active, completed, updated_at
        ), opened AS (
            INSERT INTO game.ship_adaption_intervals (character_id, node_id, generation, started_at)
            SELECT character_id, node_id, generation, $3 FROM activated a
            WHERE NOT EXISTS (SELECT 1 FROM game.ship_adaption_intervals i
                WHERE i.character_id = a.character_id AND i.ended_at IS NULL)
        )
        SELECT node_id, progress, active, completed, updated_at FROM activated",
        &[&character, &node, &at]).await?.as_ref().map(Mission::from_row))
}

/// Add positive progress only to this active task, capped at the static target.
/// None means the task is inactive, completed, or already at the supplied cap.
/// The subtraction before addition also avoids overflowing bigint near its limit.
pub async fn increment(ex: &(impl Executor + ?Sized), character: i64, node: i64, amount: i64, maximum: i64, at: i64) -> Result<Option<Progress>, Error> {
    Ok(ex.query_opt("WITH previous AS (
            SELECT node_id, progress FROM game.ship_adaption_missions
            WHERE character_id = $1 AND node_id = $2 AND active AND NOT completed
              AND $3::bigint > 0 AND progress < $4::bigint
        )
        UPDATE game.ship_adaption_missions m
        SET progress = m.progress + LEAST($3::bigint, $4::bigint - m.progress),
            carry = CASE WHEN $3::bigint >= $4::bigint - m.progress
                THEN '{\"coefficient\":\"0\",\"exponent\":0}'::jsonb ELSE m.carry END,
            updated_at = $5
        FROM previous p WHERE m.character_id = $1 AND m.node_id = p.node_id
        RETURNING m.node_id, m.progress, m.active, m.completed, m.updated_at, m.progress - p.progress AS added",
        &[&character, &node, &amount, &maximum, &at]).await?.as_ref().map(Progress::from_row))
}

/// Mark an earned task complete when unlocking its node in the same transaction.
/// Only this task loses its active flag; another active task is never cleared.
pub async fn complete(ex: &(impl Executor + ?Sized), character: i64, node: i64, required: i64, at: i64) -> Result<bool, Error> {
    Ok(ex.query_opt("WITH completed_task AS (
            UPDATE game.ship_adaption_missions SET completed = true, active = false, updated_at = $4
            WHERE character_id = $1 AND node_id = $2 AND NOT completed AND progress >= $3 AND $3::bigint > 0
            RETURNING character_id, node_id, generation
        ), closed AS (
            UPDATE game.ship_adaption_intervals i SET ended_at = $4
            FROM completed_task t WHERE i.character_id = t.character_id AND i.node_id = t.node_id
              AND i.generation = t.generation AND i.ended_at IS NULL
        )
        SELECT node_id FROM completed_task", &[&character, &node, &required, &at]).await?.is_some())
}

/// A task's immutable policy identity and exact fractional remainder.
/// There is no reset API: switching assignments retains generation one.
#[derive(Debug, PartialEq, Eq)]
pub struct Task {
    pub node_id: i64,
    pub generation: i64,
    pub content_version: String,
    pub progress: i64,
    pub completed: bool,
    pub carry: BinaryAmount,
}

impl Task {
    pub(super) fn from_row(row: &tokio_postgres::Row) -> Result<Self, Error> {
        let carry: BinaryAmount = serde_json::from_str(row.get::<_, &str>("carry")).map_err(|error| Error::Progress(error.into()))?;
        validate_remainder(&carry).map_err(Error::Progress)?;
        Ok(Self {
            node_id: row.get("node_id"), generation: row.get("generation"),
            content_version: row.get("content_version"), progress: row.get("progress"),
            completed: row.get("completed"), carry,
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Interval {
    pub node_id: i64,
    pub generation: i64,
    pub started_at: i64,
    pub ended_at: Option<i64>,
}

impl Interval {
    pub(super) fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { node_id: row.get("node_id"), generation: row.get("generation"), started_at: row.get("started_at"), ended_at: row.get("ended_at") }
    }
}

pub async fn task(ex: &(impl Executor + ?Sized), character: i64, node: i64) -> Result<Option<Task>, Error> {
    ex.query_opt("SELECT node_id, generation, task_version AS content_version, progress, completed, carry::text AS carry
        FROM game.ship_adaption_missions WHERE character_id = $1 AND node_id = $2", &[&character, &node])
        .await?.as_ref().map(Task::from_row).transpose()
}

/// Lazily initialize a task without assigning it or opening an active interval.
/// Existing task state is returned unchanged, including completed tasks. Callers
/// must lock the subject first and perform their own authorization before writing.
pub async fn ensure_inactive(ex: &(impl Executor + ?Sized), character: i64, node: i64, at: i64) -> Result<Task, Error> {
    ex.execute("INSERT INTO game.ship_adaption_missions
            (character_id, node_id, progress, active, completed, updated_at, task_version)
        SELECT character_id, $2, 0, false, false, $3, content_version
        FROM game.ship_adaption_characters WHERE character_id = $1
        ON CONFLICT (character_id, node_id) DO NOTHING", &[&character, &node, &at]).await?;
    task(ex, character, node).await?.ok_or_else(|| Error::Progress(anyhow::anyhow!("adaptation task initialization requires an existing subject")))
}

pub async fn intervals(ex: &(impl Executor + ?Sized), character: i64) -> Result<Vec<Interval>, Error> {
    Ok(ex.query("SELECT node_id, generation, started_at, ended_at FROM game.ship_adaption_intervals
        WHERE character_id = $1 ORDER BY node_id, started_at, interval_id", &[&character]).await?.iter().map(Interval::from_row).collect())
}

/// Persist a caller-prepared exact cumulative result, including sub-unit changes.
/// Historical inactive tasks remain eligible: the caller matches the occurrence
/// against retained half-open intervals before applying in the receipt transaction.
/// Use core binary_amount::accumulate_capped, not per-cycle integer truncation.
pub async fn save_progress(ex: &(impl Executor + ?Sized), character: i64, expected: &Task, progress: i64, carry: &BinaryAmount, maximum: i64, at: i64) -> Result<bool, Error> {
    validate_remainder(carry).map_err(Error::Progress)?;
    let before = serde_json::to_string(&expected.carry).map_err(|error| Error::Progress(error.into()))?;
    let after = serde_json::to_string(carry).map_err(|error| Error::Progress(error.into()))?;
    Ok(ex.execute("UPDATE game.ship_adaption_missions SET progress = $7, carry = $8::text::jsonb, updated_at = $10
        WHERE character_id = $1 AND node_id = $2 AND generation = $3 AND task_version = $4
          AND progress = $5 AND carry = $6::text::jsonb AND NOT completed
          AND $7::bigint >= progress AND $7::bigint <= $9 AND progress < $9",
        &[&character, &expected.node_id, &expected.generation, &expected.content_version, &expected.progress,
          &before, &progress, &after, &maximum, &at]).await? == 1)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UniqueTarget {
    Character(i64),
    System(i64),
}

impl UniqueTarget {
    fn parts(self) -> (i64, i64) {
        match self { Self::Character(id) => (0, id), Self::System(id) => (1, id) }
    }
}

/// First committed representative wins in either occurrence-time direction.
/// Exact 24-hour separation is accepted. Source deduplication belongs to the
/// existing journal/receipt; these rows retain only task-scoped target exclusion.
/// Caller must hold the subject lock and validate the canonical source/interval.
pub async fn accept_unique(
    ex: &(impl Executor + ?Sized), character: i64, node: i64, generation: i64,
    target: UniqueTarget, occurred_at: i64, source_namespace: &str, source_key: &str, source_ordinal: i64,
) -> Result<bool, Error> {
    let (kind, target) = target.parts();
    let day = infinity_core::consts::FILETIME_DAY;
    Ok(ex.execute("INSERT INTO game.ship_adaption_accepted
            (character_id, node_id, generation, target_kind, target_id, occurred_at, source_namespace, source_key, source_ordinal)
        SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9
        WHERE EXISTS (SELECT 1 FROM game.ship_adaption_missions
            WHERE character_id = $1 AND node_id = $2 AND generation = $3 AND NOT completed)
          AND NOT EXISTS (SELECT 1 FROM game.ship_adaption_accepted
            WHERE character_id = $1 AND node_id = $2 AND generation = $3 AND target_kind = $4 AND target_id = $5
              AND occurred_at > $6::bigint - $10::bigint AND occurred_at < $6::bigint + $10::bigint)
        ON CONFLICT DO NOTHING",
        &[&character, &node, &generation, &kind, &target, &occurred_at, &source_namespace, &source_key, &source_ordinal, &day]).await? == 1)
}
