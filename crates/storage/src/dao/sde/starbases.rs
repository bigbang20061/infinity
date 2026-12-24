//! Native tower recipes for eve/client/script/ui/inflight/moonmining.py. Preserve
//! empty arrays and both keys for validation; no publication filter or live inventory.
use crate::{Error, Executor};

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<(Option<String>, String)>, Error> {
    let rows = ex.query("SELECT key, data::text AS recipe FROM sde_native.controltowerresources", &[]).await?;
    Ok(rows.iter().map(|row| (row.get("key"), row.get("recipe"))).collect())
}
