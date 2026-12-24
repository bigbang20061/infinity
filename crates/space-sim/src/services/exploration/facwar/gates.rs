//! FW acceleration gate admission through the ordinary keeper and warp owner.
//! Typed hull exclusions and the resident fitted-module typelist are evaluated
//! at activation; only actual arrival starts defenders. Open sites have no gate.
use super::*;
use infinity_service::{identity::Identity, call::user_error};

fn refused() -> CallError { notify_error(messages::exploration::GATE_UNAVAILABLE) }

pub(crate) async fn activate_gate(c: &mut Client, gate: i64) -> Option<CallResult> {
    let identity = Identity::from_session(&c.session);
    let system = identity.system_id?;
    let site = c.world.with(system, move |actor| actor.facwar_state.sites.values()
        .find(|scene| scene.gate == Some(gate)).map(|scene| scene.row.site_id)).await.flatten()?;
    Some(activate(c, identity, gate, site, system).await)
}

async fn activate(c: &mut Client, identity: Identity, gate: i64, site_id: i64, system: i64) -> CallResult {
    if identity.station_id.is_some() { return Err(refused()); }
    let ship = identity.ship_id.ok_or_else(refused)?;
    let site = state().sites.get(&site_id).cloned().ok_or_else(refused)?;
    let definitions = policy(site.content_version.as_deref())?;
    let definition = definitions.site(site.dungeon_id.ok_or_else(refused)?).ok_or_else(refused)?.clone();
    let sde = c.sde.clone();
    let range = sde.types.attribute(definitions.layout.gate_type, definitions.layout.gate_range_attribute).ok_or_else(refused)?;
    c.world.with(system, move |actor| {
        if actor.facwar_state.sites.get(&site_id).is_none_or(|scene| scene.finishing) { return Err(refused()); }
        let ball = actor.pilot_ball(identity.char_id).filter(|b| b.id == ship && b.owner_id == identity.char_id).ok_or_else(refused)?;
        if ball.cloak != 0 || ball.mode == crate::space::MODE_WARP || !actor.visible_to(identity.char_id, gate) { return Err(refused()); }
        let gate_ball = actor.ball(gate).ok_or_else(refused)?;
        let hull = sde.types.get(ball.type_id).ok_or_else(refused)?;
        if dist(actor.sample_position(ship).ok_or_else(refused)?, actor.sample_position(gate).ok_or_else(refused)?) > range + f64::from(ball.radius) + f64::from(gate_ball.radius) {
            return Err(user_error(messages::MSG_DUN_GATE_TOO_FAR_AWAY, vec![("maxdist".into(), Value::Float(range))]));
        }
        let allowed = definition.allowed_ships_list.ok_or_else(refused)?;
        if !sde.typelists.contains(i64::from(allowed), hull.type_id, hull.group_id, hull.category_id) {
            return Err(user_error(messages::MSG_DUN_SHIP_CANNOT_WARP, Vec::new()));
        }
        if let Some(denied) = definition.denied_fitted_list {
            let illegal = actor.resident_fit(ship, |fit, _| fit.dogma.nodes().iter().any(|(key, node)| {
                if !matches!(key, infinity_dogma::Key::Module(_)) { return false; }
                sde.types.get(node.type_id).is_some_and(|module| sde.typelists.contains(i64::from(denied), module.type_id, module.group_id, module.category_id))
            })).ok_or_else(refused)?;
            if illegal { return Err(user_error(messages::MSG_DUN_SHIP_CANNOT_WARP, Vec::new())); }
        }
        Ok(())
    }).await.ok_or_else(refused)??;
    let point = landing_position(&site, true)?;
    let callback = arrival_callback(&c.db, &c.world, &site, true);
    crate::services::ship::warp_destination(&identity, &c.db, &c.world, Some(system), None,
        crate::space::system::warp::WarpDestination::Exact(point), Some(callback), Value::Dict(Vec::new())).await
}
