//! Map, Agency, policy and reserve-key reads for dynamicResourceCacheMgr.
//! Mirrors dynamicResourceSvc.py and agencyNew ESS consumers. Uses resident
//! SDE geography and initialized game.ess_systems, never creates banks on read.
//! Active reserve details use the owning actor's links, not a second link cache.
use crate::client::Client;
use infinity_service::call::{Call, CallResult};
use infinity_storage::dao::ess::systems;
use marshal::Value;
use super::wire;

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "dynamicResourceCacheMgr" || !matches!(call.method,
        "GetDBSMapData" | "GetDynamicResourceSettings" | "GetESSAgencyData" |
        "GetESSSystemDetails" | "GetESSReserveBankKeys") { return None; }
    Some(query(c, call).await)
}

async fn query(c: &Client, call: &Call<'_>) -> CallResult {
    if matches!(call.method, "GetESSReserveBankKeys" | "GetESSSystemDetails") {
        let system = wire::system_argument(c, call)?;
        if call.method == "GetESSReserveBankKeys" {
            return Ok(Value::list(c.sde.ess.reserve_keys(system).iter().copied().map(Value::Int)));
        }
        if c.sde.ess.systems().binary_search(&system).is_err() {
            return Ok(wire::inactive_details());
        }
        let mut row = systems::read(&c.db, system).await?
            .ok_or_else(|| anyhow::anyhow!("eligible ESS system was not initialized"))?;
        let live = c.world.with(system, |s| (s.ess_now(), s.ess_links(crate::space::ess::Bank::Reserve).len() as i64)).await;
        let now = if let Some((now, count)) = live { row.reserve_active_links = count; now }
            else { row.reserve_active_links = 0; infinity_core::time::filetime_now() };
        return Ok(wire::details(&row, now, &infinity_config::game().ess));
    }
    wire::boundary(c, call, 0)?;
    if call.method == "GetDynamicResourceSettings" { return Ok(wire::settings(&infinity_config::game().ess)); }
    let rows = systems::list(&c.db).await?;
    let eligible = c.sde.ess.systems();
    let rows = rows.iter().filter(|row| eligible.binary_search(&row.solar_system_id).is_ok());
    Ok(Value::Dict(rows.map(|row| (Value::Int(row.solar_system_id),
        if call.method == "GetDBSMapData" { wire::output(row.dbs_output_ppm) } else { wire::agency(row) }
    )).collect()))
}
