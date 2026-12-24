//! Bound ship.SetShipPassword from playerOwned.py. Only visible spheres
//! participate. Revalidate the same ship, observer and verifier generation
//! after leaving the actor to run the slow comparison.
use super::*;
use infinity_core::consts::GROUP_SOLAR_SYSTEM;

#[cfg(all(test, feature = "tests-services"))]
pub(super) mod tests;

pub(crate) async fn set_ship_password(c: &Client, call: &Call<'_>) -> CallResult {
    let [value] = call.args else { return Err(invalid()) };
    let text = value.as_text().ok_or_else(invalid)?;
    let identity = Identity::from_session(&c.session);
    let pilot = identity.char_id;
    let ship = identity.ship_id.ok_or_else(invalid)?;
    let system = c.session.int("solarsystemid").ok_or_else(invalid)?;
    require(call.bound && call.service == "ship" && identity.station_id.is_none()
        && call.bind_params.and_then(Value::items) == Some(&[Value::Int(system), Value::Int(GROUP_SOLAR_SYSTEM)][..])
        && (matches!(call.kwargs, Value::None) || matches!(call.kwargs, Value::Dict(v) if v.is_empty()))
        && text.chars().count() <= 50)?;
    let (token, observer, visible) = c.world.with(system, move |s| s.field_candidates(pilot, ship))
        .await.flatten().ok_or_else(invalid)?;
    let mut verified = Vec::new();
    if !text.is_empty() {
        let mut candidates = Vec::new();
        for key in visible {
            if let Some((generation, verifier)) = pos_mgr::verifier(&c.db, key.0).await? {
                if generation == key.2 { candidates.push((key, verifier)); }
            }
        }
        let text = text.into_owned();
        verified = tokio::task::spawn_blocking(move || candidates.into_iter()
            .filter_map(|(key, verifier)| verifier.matches(&text).then_some(key)).collect())
            .await.map_err(db_err)?;
    }
    require(c.world.with(system, move |s| s.apply_field_password(pilot, ship, token, observer, verified))
        .await == Some(true))?;
    Ok(Value::None)
}
