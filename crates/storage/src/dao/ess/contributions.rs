//! Gross main-bank entitlements retained per system, cycle and contributor.
//! Supports ESS automatic payments shown by `dynamicresources/client/ess`
//! using `game.ess_main_bank_contributions`. Distribution, tax and transaction
//! ownership stay with runtime settlement; this DAO does not credit wallets.

use crate::{Error, Executor};
use infinity_core::isk::IskAmount;

#[derive(Clone, Debug)]
pub struct Row {
    pub character_id: i64,
    pub amount: IskAmount,
}

impl Row {
    fn from_row(row: &tokio_postgres::Row) -> Result<Self, Error> {
        Ok(Self {
            character_id: row.get("character_id"),
            amount: crate::dao::numeric::parse_isk(row.get("amount"))?,
        })
    }
}

/// Add within the same transaction as the bank balance and source payout.
/// When several characters contribute, the caller writes ascending character IDs.
pub async fn add(
    ex: &(impl Executor + ?Sized), system: i64, cycle: i64,
    character: i64, amount: IskAmount,
) -> Result<(), Error> {
    let amount = amount.decimal();
    ex.execute(
        "INSERT INTO game.ess_main_bank_contributions (solar_system_id, cycle_id, character_id, amount)
         VALUES ($1, $2, $3, $4::text::numeric)
         ON CONFLICT (solar_system_id, cycle_id, character_id)
         DO UPDATE SET amount = game.ess_main_bank_contributions.amount + EXCLUDED.amount",
        &[&system, &cycle, &character, &amount],
    ).await?;
    Ok(())
}

pub async fn list(
    ex: &(impl Executor + ?Sized), system: i64, cycle: i64,
) -> Result<Vec<Row>, Error> {
    ex.query(
        "SELECT character_id, amount::text AS amount
         FROM game.ess_main_bank_contributions
         WHERE solar_system_id = $1 AND cycle_id = $2 ORDER BY character_id",
        &[&system, &cycle],
    ).await?.iter().map(Row::from_row).collect()
}

pub async fn clear(
    ex: &(impl Executor + ?Sized), system: i64, cycle: i64,
) -> Result<(), Error> {
    ex.execute(
        "DELETE FROM game.ess_main_bank_contributions WHERE solar_system_id = $1 AND cycle_id = $2",
        &[&system, &cycle],
    ).await?;
    Ok(())
}

/// Keep only each contributor's cent-rounded share of the remaining bank.
/// The caller locks the system and changes its balance in this transaction.
pub async fn scale(
    ex: &(impl Executor + ?Sized), system: i64, cycle: i64,
    old: IskAmount, new: IskAmount,
) -> Result<(), Error> {
    let old = old.cents().to_string();
    let new = new.cents().to_string();
    ex.execute(
        "WITH scaled AS MATERIALIZED (
            SELECT character_id,
                div(amount * 100 * $4::text::numeric, NULLIF($3::text::numeric, 0)) / 100 AS amount
            FROM game.ess_main_bank_contributions
            WHERE solar_system_id = $1 AND cycle_id = $2
         ), removed AS (
            DELETE FROM game.ess_main_bank_contributions c USING scaled s
            WHERE c.solar_system_id = $1 AND c.cycle_id = $2
                AND c.character_id = s.character_id AND COALESCE(s.amount, 0) = 0
         )
         UPDATE game.ess_main_bank_contributions c SET amount = s.amount FROM scaled s
         WHERE c.solar_system_id = $1 AND c.cycle_id = $2
            AND c.character_id = s.character_id AND s.amount > 0",
        &[&system, &cycle, &old, &new],
    ).await?;
    Ok(())
}
