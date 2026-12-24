//! Owner trace clicks and the existing atomic boarding cohort consumer.
//! Mirrors filamentSpoolup.JumpThroughRandomFilamentGate. Original connections
//! become Ready before game locks, then the complete frozen cohort is checked
//! in one source actor turn. Destination selection uses current resident pools
//! and committed activity. No filament item is read or debited during transfer.
use infinity_core::{consts::AU, time::{filetime_now, filetime_ticks_from_seconds}};
use infinity_service::call::db_err;
use crate::{space::{self, System, CLOAK_RESTORE}, services::ship::{self, balls, conduit::Arrival},
    space::system::boarding::{self, TransitionShipHold}};
use super::*;

/// Deep-space policy: one AU outside the sphere enclosing every current ball.
/// Keeping each admitted hull's source offset retains the cohort's formation.
fn landing(s: &System, offset: infinity_core::vector::V3, direction: infinity_core::vector::V3) -> infinity_core::vector::V3 {
    let extent = s.balls().map(|ball| space::len(ball.position_at(s.now_ms())) + f64::from(ball.radius)).fold(0.0, f64::max);
    space::add(space::scale(direction, extent + AU), offset)
}

pub(super) async fn jump(c: &mut Client, trace: i64) -> CallResult {
    let anchor = OnlineSession::from_session(&c.session).ok_or_else(unavailable)?;
    if anchor.station_id.is_some() { return Err(failure(Code::ShipIsDocked, [anchor.character_id])); }
    let source = anchor.system_id.ok_or_else(unavailable)?;
    let reservation = trace::reserve(trace, anchor.character_id, source)?;
    let record = reservation.record.clone();
    if record.members[0].expected != anchor { return Err(failure(Code::InvalidOwner, [anchor.character_id])); }
    let mut participants = vec![(anchor.clone(), c.notify_tx.clone())];
    let mut terminals = Vec::with_capacity(record.members.len() - 1);
    for member in record.members.iter().skip(1) {
        let expected = member.expected.clone();
        let account = expected.user_id.ok_or_else(|| failure(Code::InvalidFleet, [expected.character_id]))?;
        let (ready, receipt) = tokio::sync::oneshot::channel();
        let (terminal, outcome) = tokio::sync::oneshot::channel();
        if !crate::live_sessions::transport(account, crate::client::lifecycle::TransportRequest::Conduit {
            expected: expected.clone(), ready, terminal: outcome,
        }) { return Err(failure(Code::InvalidFleet, [expected.character_id])); }
        let sender = receipt.await.map_err(|_| failure(Code::InvalidFleet, [expected.character_id]))?;
        participants.push((expected, sender));
        terminals.push(terminal);
    }
    admission::boundary(c, &record.members, &record.attributes).await?;
    let members = record.members.clone();
    c.world.with(source, move |s| admission::check_fields(s, &members)).await.ok_or_else(unavailable)??;
    let dest = destination::choose(&c.db, &c.sde, source, anchor.character_id, &record.attributes).await?;
    // Cold destination loading is outside physical/snapshot gates; the loader's
    // own existing economy guard is not a filament business market lock.
    c.world.system(dest).await.map_err(db_err)?;
    let source_admission = c.world.admission(source).map_err(db_err)?;
    let destination_admission = c.world.admission(dest).map_err(db_err)?;
    let ships: Vec<_> = record.members.iter().filter_map(|member| member.expected.ship_id).collect();
    let held = boarding::quiesce_ship_loaded(&c.world, source, &ships).await
        .map_err(|reason| reason.into_call_error(unavailable()))?;
    let ancestry = ship::ancestry(&c.sde, dest)?;
    let until = filetime_now() + filetime_ticks_from_seconds(ship::JUMP_CLOAK_SECONDS);
    let direction = crate::services::rand_dir();
    let center = record.position;
    let mut members = Vec::with_capacity(participants.len());
    for (expected, sender) in &participants {
        let character = expected.character_id;
        let ship = expected.ship_id.ok_or_else(unavailable)?;
        let ball = c.world.with(source, move |s| s.sampled_ball(ship)).await.flatten().ok_or_else(unavailable)?;
        let offset = space::sub(ball.pos, center);
        let position = c.world.with(dest, move |s| landing(s, offset, direction)).await.ok_or_else(unavailable)?;
        let row = infinity_storage::dao::items::space_ships::FreeShip { item_id: ship, type_id: ball.type_id, owner_id: ball.owner_id,
            corporation_id: ball.corp_id, alliance_id: ball.alliance_id, pos: position };
        let security = crate::services::crimewatch::security_status(&c.db, character).await?;
        let mut prepared = balls::piloted(&c.db, c.sde.clone(), &row, character, security).await?;
        prepared.ball.cloak = CLOAK_RESTORE;
        prepared.ball.cloak_until = until;
        members.push(boarding::conduit::Member { expected: expected.clone(), prepared, position, fatigue: 0.0, sender: sender.clone() });
    }
    let ship_hold = c.world.lock_ships(&ships).await;
    let mut gates = vec![c.world.lock_condition_snapshot(source.min(dest)).await.map_err(db_err)?];
    if source != dest { gates.push(c.world.lock_condition_snapshot(source.max(dest)).await.map_err(db_err)?); }
    source_admission.check().map_err(db_err)?;
    destination_admission.check().map_err(db_err)?;
    let checked = reservation.clone();
    let sde = c.sde.clone();
    let (transition, cost) = c.world.with(source, move |s| {
        if !checked.valid() || filetime_now() >= record.expires || filetime_now() < record.ready { return Err(unavailable()); }
        admission::fleet_commit(record.fleet.as_ref(), &record.members, || {
            let capacities = admission::live(s, &sde, &record.members, &record.attributes, record.position, Some(trace))?;
            let mut transition = s.begin_condition_transitions(&ships).ok_or_else(unavailable)?;
            transition.held_loaded = Some(held);
            transition.ship_hold = Some(TransitionShipHold::Many(ship_hold));
            Ok((transition, Cost { reservation: checked.clone(), capacities }))
        })
    }).await.ok_or_else(unavailable)??;
    let plan = boarding::conduit::Plan { source, dest, ancestry, cloak_until: until, members, anchor: anchor.character_id,
        cost: boarding::conduit::Cost::Filament(cost) };
    let (reply, result) = tokio::sync::oneshot::channel();
    let completion = Box::new(move |outcome: Result<Vec<Arrival>, CallError>| {
        match outcome {
            Ok(mut arrivals) => {
                let anchor = arrivals.remove(0);
                for (sender, arrival) in terminals.into_iter().zip(arrivals) { let _ = sender.send(arrival); }
                let _ = reply.send(Ok(anchor));
            }
            Err(error) => { drop(terminals); let _ = reply.send(Err(error)); }
        }
    });
    c.world.checkpoint_conduit(c.db.clone(), plan, transition, None, gates,
        (source_admission, Some(destination_admission)), completion).await?;
    let arrival = c.wait_conduit(result).await.map_err(|_| unavailable())??;
    arrival.apply(c);
    Ok(Value::None)
}
