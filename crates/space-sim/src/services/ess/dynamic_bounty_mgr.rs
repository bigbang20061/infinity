//! Current-system DBS read adapter for dynamicResourceSvc.py.
//! Uses initialized game.ess_systems and resident ESS eligibility. No writes or
//! query-side initialization; systems outside ESS have no active DBS output.
use crate::client::Client;
use infinity_service::call::{Call, CallResult};
use infinity_storage::dao::ess::systems;
use marshal::Value;
use super::wire;

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "dynamicBountyMgr" || call.method != "GetOutputForClientSolarSystem" { return None; }
    Some(query(c, call).await)
}

async fn query(c: &Client, call: &Call<'_>) -> CallResult {
    let identity = wire::boundary(c, call, 0)?;
    let Some(system) = identity.system_id.filter(|id| c.sde.ess.systems().binary_search(id).is_ok()) else {
        return Ok(Value::tuple([Value::None, Value::Bool(false)]));
    };
    let row = systems::read(&c.db, system).await?
        .ok_or_else(|| anyhow::anyhow!("eligible ESS system was not initialized"))?;
    Ok(Value::tuple([wire::output(row.dbs_output_ppm), Value::Bool(true)]))
}
