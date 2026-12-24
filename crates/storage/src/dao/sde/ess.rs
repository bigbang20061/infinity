//! Startup-only projection of live `sde_native.essreservekeys` for
//! `dynamicresources/common/ess/data.py` key identities, pulses and location lists.
//! The resident ESS constructor validates these rows; runtime bank state and
//! private server location-list membership are not loaded here.

use crate::{Error, Executor};
use infinity_sde::rows::ess::ReserveKey;

fn from_row(row: &tokio_postgres::Row) -> ReserveKey {
    ReserveKey {
        key_type_id: row.get("key_type_id"),
        total_pulses: row.get("total_pulses"),
        location_list_id: row.get("location_list_id"),
    }
}

pub async fn load(ex: &(impl Executor + ?Sized)) -> Result<Vec<ReserveKey>, Error> {
    let rows = ex.query(
        "SELECT (data->>'keyTypeID')::bigint AS key_type_id, (data->>'totalPulses')::bigint AS total_pulses, (data->>'locationListID')::bigint AS location_list_id FROM sde_native.essreservekeys ORDER BY key_type_id",
        &[],
    ).await?;
    Ok(rows.iter().map(from_row).collect())
}
