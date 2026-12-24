//! Native PI schematics for startup. The business ID is the native key, not row_no.
use crate::{Error, Executor};
use infinity_sde::planetary::SchematicRow;

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<SchematicRow>, Error> {
    let rows = ex.query("SELECT key, data::text AS data FROM sde_native.schematics ORDER BY row_no", &[]).await?;
    Ok(rows.iter().map(|row| SchematicRow {
        key: row.get("key"), data: row.get("data"),
    }).collect())
}
