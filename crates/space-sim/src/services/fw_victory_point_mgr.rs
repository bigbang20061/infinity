//! Persistent victory point reads for fwVictoryPointSvc.py.
//! Uses saved game.fw_systems; no capture-progress producer is implemented here.
use infinity_service::call::{db_err, Call, CallResult};
use crate::client::Client;
use marshal::Value;
pub(super) async fn dispatch(c: &Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "fwVictoryPointMgr" || !matches!(call.method, "GetLocalVictoryPointState" | "GetAllVictoryPointStates") { return None; }
    Some(async {
        let rows = super::facwar::occupation::snapshot(&c.db).await.map_err(db_err)?;
        Ok(if call.method == "GetLocalVictoryPointState" {
            let state = c.session.int("solarsystemid2").and_then(|id| rows.get(&id)).map(super::facwar::occupation::victory).unwrap_or(Value::None);
            Value::tuple([c.session.get("solarsystemid2").clone(), state])
        } else { Value::Dict(rows.values().map(|r| (Value::Int(r.system_id), super::facwar::occupation::victory(r))).collect()) })
    }.await)
}
#[cfg(all(test, feature = "tests-content"))]
mod tests;
