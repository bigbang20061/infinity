//! corpStationMgr service admission consumed by dockedUI/controllers/stationController.py.
//! Uses session docking, startup station restrictions and shared standing authority.
//! This preflight does not replace each service's own mutation authorization.
use super::*;
use infinity_core::messages;
use infinity_service::call::{notify_error, user_error};

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.method != "DoStandingCheckForStationService" { return None; }
    Some(check(c, call).await)
}

async fn check(c: &Client, call: &Call<'_>) -> CallResult {
    let [Value::Int(service)] = call.args else { return Err(notify_error(messages::map::INVALID_MAP_REQUEST)); };
    let service = i32::try_from(*service).map_err(|_| notify_error(messages::map::INVALID_MAP_REQUEST))?;
    if service <= 0 || !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(entries) if entries.is_empty()) {
        return Err(notify_error(messages::map::INVALID_MAP_REQUEST));
    }
    let character = c.session.int("charid").filter(|id| *id > 0).ok_or_else(|| user_error(messages::MSG_CHARACTER_NOT_FOUND, vec![]))?;
    let station = c.session.int("stationid").and_then(|id| c.sde.map.station(id)).ok_or_else(|| user_error(messages::MSG_NOT_AT_STATION, vec![]))?;
    if service == standings::OFFICE_RENTAL {
        let corporation = c.session.int("corpid").filter(|id| *id > 0).ok_or_else(|| user_error(messages::MSG_CHARACTER_NOT_FOUND, vec![]))?;
        let pin = crate::lua::content_policy("corporation_standings")?;
        let policy = pin.corporation_standings().ok_or_else(|| db_err(anyhow::anyhow!("invalid corporation standings policy domain")))?;
        standings::check(&c.db, &c.sde, corporation, station, service, Some(policy)).await?;
    } else {
        standings::check(&c.db, &c.sde, character, station, service, None).await?;
    }
    Ok(Value::None)
}
