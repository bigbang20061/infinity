//! Reinforcement and transfer defaults; each setter preserves the other field.
use crate::{Error, Executor};
use tokio_postgres::Row;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Defaults {
    pub reinforce_hour: i64,
    pub accept_structures: bool,
}
impl Default for Defaults {
    fn default() -> Self { Self { reinforce_hour: 18, accept_structures: false } }
}
impl Defaults {
    fn from_row(row: &Row) -> Self {
        Self { reinforce_hour: row.get("reinforce_hour"), accept_structures: row.get("accept_structures") }
    }
}

pub async fn get(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Defaults, Error> {
    Ok(ex.query_opt("SELECT reinforce_hour, accept_structures FROM game.corporation_structure_defaults
        WHERE corporation_id = $1", &[&corp]).await?.as_ref().map(Defaults::from_row).unwrap_or_default())
}

pub async fn lock(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Defaults, Error> {
    Ok(ex.query_opt("SELECT reinforce_hour, accept_structures FROM game.corporation_structure_defaults
        WHERE corporation_id = $1 FOR UPDATE", &[&corp]).await?.as_ref().map(Defaults::from_row).unwrap_or_default())
}

pub async fn set_hour(ex: &(impl Executor + ?Sized), corp: i64, hour: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.corporation_structure_defaults (corporation_id, reinforce_hour) VALUES ($1, $2)
        ON CONFLICT (corporation_id) DO UPDATE SET reinforce_hour = EXCLUDED.reinforce_hour", &[&corp, &hour]).await?;
    Ok(())
}

pub async fn set_accept(ex: &(impl Executor + ?Sized), corp: i64, accept: bool) -> Result<(), Error> {
    ex.execute("INSERT INTO game.corporation_structure_defaults (corporation_id, accept_structures) VALUES ($1, $2)
        ON CONFLICT (corporation_id) DO UPDATE SET accept_structures = EXCLUDED.accept_structures", &[&corp, &accept]).await?;
    Ok(())
}
