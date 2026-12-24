//! Separate theft history and automatic-payment recipient accounting.
//! Mirrors `dynamicresources/client/ui/transaction_history_window_controller.py`
//! theft reads from `game.ess_bank_thefts`; automatic gross payments are written
//! only to `game.ess_autopay_history`. Runtime owns wallets and transactions;
//! this module supplies neither theft mechanics nor net/tax reconstruction.

use crate::{Error, Executor};
use infinity_core::isk::IskAmount;

#[derive(Clone, Debug)]
pub struct Theft {
    pub character_id: i64,
    pub amount: IskAmount,
    pub last_theft: i64,
}

impl Theft {
    fn from_row(row: &tokio_postgres::Row) -> Result<Self, Error> {
        Ok(Self {
            character_id: row.get("character_id"),
            amount: crate::dao::numeric::parse_isk(row.get("amount"))?,
            last_theft: row.get("last_theft"),
        })
    }
}

pub async fn thefts(
    ex: &(impl Executor + ?Sized), system: i64, reserve: bool,
) -> Result<Vec<Theft>, Error> {
    // Persistent bank discriminator: main = 0, reserve = 1 (schema CHECK).
    let bank = i32::from(reserve);
    ex.query(
        "SELECT character_id, amount::text AS amount, occurred_at AS last_theft
         FROM game.ess_bank_thefts WHERE solar_system_id = $1 AND bank = $2
         ORDER BY occurred_at DESC, theft_id DESC",
        &[&system, &bank],
    ).await?.iter().map(Theft::from_row).collect()
}

/// Record only actual positive bond face value in the bank settlement transaction.
pub async fn record_theft(
    ex: &(impl Executor + ?Sized), system: i64, reserve: bool,
    character: i64, amount: IskAmount, now: i64,
) -> Result<(), Error> {
    let bank = i32::from(reserve);
    let amount = amount.decimal();
    ex.execute(
        "INSERT INTO game.ess_bank_thefts (solar_system_id, bank, character_id, amount, occurred_at)
         SELECT $1, $2, $3, $4::text::numeric, $5 WHERE $4::text::numeric > 0",
        &[&system, &bank, &character, &amount, &now],
    ).await?;
    Ok(())
}

/// Record each recipient in the same transaction as their wallet credit and
/// guarded system transition. Duplicate keys abort rather than mask a double credit.
pub async fn record_autopay(
    ex: &(impl Executor + ?Sized), system: i64, cycle: i64,
    character: i64, gross: IskAmount, now: i64,
) -> Result<(), Error> {
    let gross = gross.decimal();
    ex.execute(
        "INSERT INTO game.ess_autopay_history (solar_system_id, cycle_id, character_id, gross, occurred_at)
         VALUES ($1, $2, $3, $4::text::numeric, $5)",
        &[&system, &cycle, &character, &gross, &now],
    ).await?;
    Ok(())
}
