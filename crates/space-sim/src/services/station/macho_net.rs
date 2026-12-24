//! Macho network time, configuration and live pilot statistics.
//! Mirrors mapSvc.GetInfoOnPilotsBySolarSystemIDs; pilot counts use World online
//! sessions, never database presence or cached counts.
use super::*;
pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.method {
        "GetTime" => Some(Ok(Value::Int(infinity_core::time::filetime_now()))),
        "GetGlobalConfig" => Some(Ok(c.cfg.global_config())),
        "GetClusterGameStatisticsForClient" => Some(statistics(c, call)),
        _ => None,
    }
}

fn statistics(c: &Client, call: &Call<'_>) -> CallResult {
    use infinity_core::{consts::KNOWN_SPACE_SYSTEM_START, messages};
    use infinity_service::call::notify_error;
    let [key, default] = call.args else { return Err(notify_error(messages::map::INVALID_MAP_REQUEST)); };
    if !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(entries) if entries.is_empty()) {
        return Err(notify_error(messages::map::INVALID_MAP_REQUEST));
    }
    if key.as_text().as_deref() != Some("EVE") { return Ok(default.clone()); }
    let mut total = std::collections::BTreeMap::<i64, i64>::new();
    let mut docked = std::collections::BTreeMap::<i64, i64>::new();
    for session in c.world.online_sessions() {
        let Some(system) = session.system_id.filter(|id| *id >= KNOWN_SPACE_SYSTEM_START && c.sde.map.system(*id).is_some()) else { continue };
        let key = system - KNOWN_SPACE_SYSTEM_START;
        *total.entry(key).or_default() += 1;
        if session.station_id.is_some() { *docked.entry(key).or_default() += 1; }
    }
    let dict = |counts: std::collections::BTreeMap<i64, i64>| Value::Dict(counts.into_iter().map(|(id, count)| (Value::Int(id), Value::Int(count))).collect());
    Ok(Value::tuple([dict(total), dict(docked), Value::Int(1)]))
}

#[cfg(all(test, feature = "tests-services"))] mod tests;
