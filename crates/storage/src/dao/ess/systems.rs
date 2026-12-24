//! Persistent ESS bank balances, output periods and automatic-payment clocks.
//! Mirrors `dynamicresources/client/ess` and the dynamic resource service reads
//! over `game.ess_systems`. Callers own transactions, policy and notifications;
//! this DAO creates neither inventory rows nor physical ESS beacons.

use crate::{Error, Executor};
use infinity_core::isk::IskAmount;

#[derive(Clone, Debug)]
pub struct Row {
    pub solar_system_id: i64,
    pub ess_item_id: i64,
    pub beacon_item_id: Option<i64>,
    pub gate_item_id: Option<i64>,
    pub unlocker_char_id: Option<i64>,
    pub dbs_output_ppm: i64,
    pub main_bank_isk: IskAmount,
    pub reserve_bank_isk: IskAmount,
    pub cycle_id: i64,
    pub cycle_started_at: i64,
    pub next_autopay_at: i64,
    pub dbs_period_id: i64,
    pub dbs_period_started_at: i64,
    pub next_dbs_at: i64,
    pub period_bounty_cents: i128,
    pub last_activity_at: i64,
    pub reserve_pulses_total: i64,
    pub reserve_pulses_remaining: i64,
    pub reserve_last_pulse_at: Option<i64>,
    pub reserve_active_links: i64,
    pub vault_open: bool,
    pub revision: i64,
}

impl Row {
    fn from_row(row: &tokio_postgres::Row) -> Result<Self, Error> {
        Ok(Self {
            solar_system_id: row.get("solar_system_id"),
            ess_item_id: row.get("ess_item_id"),
            beacon_item_id: row.get("beacon_item_id"),
            gate_item_id: row.get("gate_item_id"),
            unlocker_char_id: row.get("unlocker_char_id"),
            dbs_output_ppm: row.get("dbs_output_ppm"),
            main_bank_isk: crate::dao::numeric::parse_isk(row.get("main_bank_isk"))?,
            reserve_bank_isk: crate::dao::numeric::parse_isk(row.get("reserve_bank_isk"))?,
            cycle_id: row.get("cycle_id"),
            cycle_started_at: row.get("cycle_started_at"),
            next_autopay_at: row.get("next_autopay_at"),
            dbs_period_id: row.get("dbs_period_id"),
            dbs_period_started_at: row.get("dbs_period_started_at"),
            next_dbs_at: row.get("next_dbs_at"),
            period_bounty_cents: row.get::<_, &str>("period_bounty_cents")
                .parse::<i128>().map_err(|error| Error::Progress(error.into()))?,
            last_activity_at: row.get("last_activity_at"),
            reserve_pulses_total: row.get("reserve_pulses_total"),
            reserve_pulses_remaining: row.get("reserve_pulses_remaining"),
            reserve_last_pulse_at: row.get("reserve_last_pulse_at"),
            reserve_active_links: row.get("reserve_active_links"),
            vault_open: row.get("vault_open"),
            revision: row.get("revision"),
        })
    }
}

pub async fn read(ex: &(impl Executor + ?Sized), system: i64) -> Result<Option<Row>, Error> {
    ex.query_opt(
        "SELECT solar_system_id, ess_item_id, beacon_item_id, gate_item_id, unlocker_char_id, dbs_output_ppm,
            main_bank_isk::text AS main_bank_isk, reserve_bank_isk::text AS reserve_bank_isk,
            cycle_id, cycle_started_at, next_autopay_at, dbs_period_id,
            dbs_period_started_at, next_dbs_at, period_bounty_cents::text AS period_bounty_cents,
            last_activity_at, reserve_pulses_total, reserve_pulses_remaining,
            reserve_last_pulse_at, reserve_active_links, vault_open, revision
         FROM game.ess_systems WHERE solar_system_id = $1", &[&system],
    ).await?.as_ref().map(Row::from_row).transpose()
}

/// Call inside the business transaction before changing banks or period state.
pub async fn lock(ex: &(impl Executor + ?Sized), system: i64) -> Result<Option<Row>, Error> {
    ex.query_opt(
        "SELECT solar_system_id, ess_item_id, beacon_item_id, gate_item_id, unlocker_char_id, dbs_output_ppm,
            main_bank_isk::text AS main_bank_isk, reserve_bank_isk::text AS reserve_bank_isk,
            cycle_id, cycle_started_at, next_autopay_at, dbs_period_id,
            dbs_period_started_at, next_dbs_at, period_bounty_cents::text AS period_bounty_cents,
            last_activity_at, reserve_pulses_total, reserve_pulses_remaining,
            reserve_last_pulse_at, reserve_active_links, vault_open, revision
         FROM game.ess_systems WHERE solar_system_id = $1 FOR UPDATE", &[&system],
    ).await?.as_ref().map(Row::from_row).transpose()
}

pub async fn list(ex: &(impl Executor + ?Sized)) -> Result<Vec<Row>, Error> {
    ex.query(
        "SELECT solar_system_id, ess_item_id, beacon_item_id, gate_item_id, unlocker_char_id, dbs_output_ppm,
            main_bank_isk::text AS main_bank_isk, reserve_bank_isk::text AS reserve_bank_isk,
            cycle_id, cycle_started_at, next_autopay_at, dbs_period_id,
            dbs_period_started_at, next_dbs_at, period_bounty_cents::text AS period_bounty_cents,
            last_activity_at, reserve_pulses_total, reserve_pulses_remaining,
            reserve_last_pulse_at, reserve_active_links, vault_open, revision
         FROM game.ess_systems ORDER BY solar_system_id", &[],
    ).await?.iter().map(Row::from_row).collect()
}

/// Supplied scene identities are ignored; re-read all three allocated IDs after insertion.
pub async fn insert(ex: &(impl Executor + ?Sized), row: &Row) -> Result<bool, Error> {
    let main = row.main_bank_isk.decimal();
    let reserve = row.reserve_bank_isk.decimal();
    let pressure = row.period_bounty_cents.to_string();
    Ok(ex.execute(
        "INSERT INTO game.ess_systems (
            solar_system_id, ess_item_id, beacon_item_id, gate_item_id, unlocker_char_id,
            dbs_output_ppm, main_bank_isk, reserve_bank_isk,
            cycle_id, cycle_started_at, next_autopay_at, dbs_period_id,
            dbs_period_started_at, next_dbs_at, period_bounty_cents, last_activity_at,
            reserve_pulses_total, reserve_pulses_remaining, reserve_last_pulse_at,
            reserve_active_links, vault_open, revision)
         VALUES ($1, nextval('game.items_item_id_seq'), nextval('game.items_item_id_seq'),
            nextval('game.items_item_id_seq'), $19, $2, $3::text::numeric, $4::text::numeric,
            $5, $6, $7, $8, $9, $10, $11::text::numeric, $12, $13, $14, $15, $16, $17, $18)
         ON CONFLICT (solar_system_id) DO NOTHING",
        &[&row.solar_system_id, &row.dbs_output_ppm, &main, &reserve,
            &row.cycle_id, &row.cycle_started_at, &row.next_autopay_at, &row.dbs_period_id,
            &row.dbs_period_started_at, &row.next_dbs_at, &pressure, &row.last_activity_at,
            &row.reserve_pulses_total, &row.reserve_pulses_remaining, &row.reserve_last_pulse_at,
            &row.reserve_active_links, &row.vault_open, &row.revision, &row.unlocker_char_id],
    ).await? == 1)
}

/// Preserve all allocated scene identities. A stale revision returns false; the caller
/// must roll back and advance its local revision only after a successful save.
pub async fn save(ex: &(impl Executor + ?Sized), row: &Row) -> Result<bool, Error> {
    let main = row.main_bank_isk.decimal();
    let reserve = row.reserve_bank_isk.decimal();
    let pressure = row.period_bounty_cents.to_string();
    Ok(ex.execute(
        "UPDATE game.ess_systems SET dbs_output_ppm = $2,
            main_bank_isk = $3::text::numeric, reserve_bank_isk = $4::text::numeric,
            cycle_id = $5, cycle_started_at = $6, next_autopay_at = $7,
            dbs_period_id = $8, dbs_period_started_at = $9, next_dbs_at = $10,
            period_bounty_cents = $11::text::numeric, last_activity_at = $12,
            reserve_pulses_total = $13, reserve_pulses_remaining = $14,
            reserve_last_pulse_at = $15, reserve_active_links = $16, vault_open = $17,
            unlocker_char_id = $19, revision = revision + 1
         WHERE solar_system_id = $1 AND revision = $18 AND revision < 9223372036854775807",
        &[&row.solar_system_id, &row.dbs_output_ppm, &main, &reserve,
            &row.cycle_id, &row.cycle_started_at, &row.next_autopay_at, &row.dbs_period_id,
            &row.dbs_period_started_at, &row.next_dbs_at, &pressure, &row.last_activity_at,
            &row.reserve_pulses_total, &row.reserve_pulses_remaining, &row.reserve_last_pulse_at,
            &row.reserve_active_links, &row.vault_open, &row.revision, &row.unlocker_char_id],
    ).await? == 1)
}

/// Allocate missing companion identities lazily while the caller holds the
/// system row lock. Existing identities remain unchanged across cold loads.
pub async fn ensure_companions(
    ex: &(impl Executor + ?Sized), system: i64,
) -> Result<Option<Row>, Error> {
    ex.query_opt(
        "UPDATE game.ess_systems SET
            beacon_item_id = COALESCE(beacon_item_id, nextval('game.items_item_id_seq')),
            gate_item_id = COALESCE(gate_item_id, nextval('game.items_item_id_seq'))
         WHERE solar_system_id = $1
         RETURNING solar_system_id, ess_item_id, beacon_item_id, gate_item_id, unlocker_char_id, dbs_output_ppm,
            main_bank_isk::text AS main_bank_isk, reserve_bank_isk::text AS reserve_bank_isk,
            cycle_id, cycle_started_at, next_autopay_at, dbs_period_id,
            dbs_period_started_at, next_dbs_at, period_bounty_cents::text AS period_bounty_cents,
            last_activity_at, reserve_pulses_total, reserve_pulses_remaining,
            reserve_last_pulse_at, reserve_active_links, vault_open, revision",
        &[&system],
    ).await?.as_ref().map(Row::from_row).transpose()
}
