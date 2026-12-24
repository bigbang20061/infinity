//! Startup-only assembly of PI definitions after inventory and dogma have loaded.
use crate::db::Db;
use infinity_sde::{dogma::Dogma, planetary::Definitions, types::Types};

pub(super) async fn load(db: &Db, types: &Types, dogma: &Dogma) -> anyhow::Result<Definitions> {
    let rows = infinity_storage::dao::sde::planetary::load(db).await?;
    Definitions::from_rows(types, dogma, rows)
}
