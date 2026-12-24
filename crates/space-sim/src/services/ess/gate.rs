//! ESS-only keeper acceleration-gate admission.
//! Mirrors keeper.ActivateAccelerationGate. The actor identifies the persistent
//! ESS gate, samples real ship/gate positions and checks the retained policy;
//! ordinary dungeon gates fall through. Movement uses the shared warp/arrival
//! owner, never a position mutation or teleport fallback. No database is read here.
use crate::{client::Client, space::{self, system::warp::WarpDestination}};
use infinity_core::{consts::CATEGORY_SHIP, messages};
use infinity_service::{call::{Call, CallError, CallResult, notify_error, user_error}, identity::Identity};
use marshal::Value;

fn refused() -> CallError { notify_error(messages::exploration::GATE_UNAVAILABLE) }

pub(crate) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "keeper" || call.method != "ActivateAccelerationGate" { return None; }
    let gate = call.args.first()?.as_int().filter(|id| *id > 0)?;
    let identity = Identity::from_session(&c.session);
    let system = identity.system_id?;
    let character = identity.char_id;
    let ship = identity.ship_id;
    let in_space = identity.station_id.is_none();
    let valid_args = call.args.len() == 1;
    let denied_list = super::content::prepare().and_then(|pin| super::content::rules(&pin).map(|rules| rules.gate_denied_typelist));
    let sde = c.sde.clone();
    let admission = c.world.with(system, move |actor| {
        let (destination, range) = actor.ess_gate(gate)?;
        Some((|| {
            if !in_space || !valid_args { return Err(refused()); }
            let denied_list = denied_list?;
            let ship = ship.ok_or_else(refused)?;
            let ball = actor.pilot_ball(character).filter(|ball| ball.id == ship && ball.owner_id == character).ok_or_else(refused)?;
            if ball.cloak != 0 || ball.mode == space::MODE_WARP || !actor.visible_to(character, gate) { return Err(refused()); }
            let hull = sde.types.get(ball.type_id).ok_or_else(refused)?;
            if hull.category_id != Some(CATEGORY_SHIP)
                || sde.typelists.contains(denied_list, hull.type_id, hull.group_id, hull.category_id) {
                return Err(user_error(messages::MSG_DUN_SHIP_CANNOT_WARP, Vec::new()));
            }
            let hull_radius = f64::from(ball.radius);
            let gate_ball = actor.ball(gate).ok_or_else(refused)?;
            let gate_radius = f64::from(gate_ball.radius);
            let position = actor.sample_position(ship).ok_or_else(refused)?;
            let gate_position = actor.sample_position(gate).ok_or_else(refused)?;
            if space::dist(position, gate_position) > range + hull_radius + gate_radius {
                return Err(user_error(messages::MSG_DUN_GATE_TOO_FAR_AWAY, vec![("maxdist".into(), Value::Float(range))]));
            }
            Ok(destination)
        })())
    }).await.flatten()?;
    Some(match admission {
        Err(error) => Err(error),
        Ok(point) => crate::services::ship::warp_destination(&identity, &c.db, &c.world, Some(system), None,
            WarpDestination::Exact(point), None, Value::Dict(Vec::new())).await,
    })
}
