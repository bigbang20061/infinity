//! Fleet authority for random-jump filaments, consumed by randomJumpMgr.
//! Mirrors fleetSvc.py membership and command roles; consent is the persistent
//! agreeFleetRandomJumpEnabled character setting, read by the feature caller.
//! These structural seats are process-local and do not survive restart. Conduit
//! opt-outs do not apply; ship, location, radius and capacity checks belong to the actor.

use super::*;
use infinity_core::session::OnlineSession;
use std::sync::Arc;

#[derive(Clone)]
struct Seat {
    identity: Arc<()>,
    session: i64,
    wing: i64,
    squad: i64,
    role: i64,
    job: i64,
}

#[derive(Clone)]
pub(crate) struct Selection {
    fleet: i64,
    anchor: i64,
    seats: HashMap<i64, Seat>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reason { NotInFleet, Role, Changed }

/// Snapshot all connected fleet members, including the initiator, in session order.
/// The actor selects the complete in-range participant set without silently dropping refusals.
pub(crate) fn snapshot(anchor: i64, session: i64) -> Result<(Selection, Vec<(i64, i64)>), Reason> {
    let st = state();
    let fleet = *st.of.get(&anchor).ok_or(Reason::NotInFleet)?;
    if !st.is_member(fleet, anchor) { return Err(Reason::NotInFleet); }
    let members = &st.fleets[&fleet].members;
    let initiator = &members[&anchor];
    if initiator.active_session != Some(session) { return Err(Reason::Changed); }
    if initiator.job & JOB_CREATOR == 0 && !warp::can_command(initiator) { return Err(Reason::Role); }
    let seats: HashMap<_, _> = members.iter().filter(|(character, _)|
        st.is_member(fleet, **character))
        .filter_map(|(&character, member)| Some((character, Seat {
            identity: member.beacon_seat.clone(),
            session: member.active_session?,
            wing: member.wing,
            squad: member.squad,
            role: member.role,
            job: member.job,
        }))).collect();
    let mut candidates: Vec<_> = seats.iter().map(|(&character, seat)| (character, seat.session)).collect();
    candidates.sort_unstable_by_key(|&(character, session)| (session, character));
    Ok((Selection { fleet, anchor, seats }, candidates))
}

/// Hold the sole fleet lock through caller actor checks and transition admission.
/// Every participant must still occupy its original structural seat and session;
/// leaving and rejoining with the same session cannot reuse a frozen selection.
pub(crate) fn commit<T>(selection: &Selection, members: &[OnlineSession], f: impl FnOnce() -> T) -> Result<T, Reason> {
    let st = state();
    let fleet = st.fleets.get(&selection.fleet).ok_or(Reason::Changed)?;
    if !members.iter().any(|member| member.character_id == selection.anchor) { return Err(Reason::Changed); }
    for expected in members {
        let seat = selection.seats.get(&expected.character_id).ok_or(Reason::Changed)?;
        if !st.is_member(selection.fleet, expected.character_id) { return Err(Reason::Changed); }
        let member = fleet.members.get(&expected.character_id).ok_or(Reason::Changed)?;
        if expected.session_id != seat.session || member.active_session != Some(seat.session)
            || !Arc::ptr_eq(&member.beacon_seat, &seat.identity)
            || (member.wing, member.squad, member.role, member.job) != (seat.wing, seat.squad, seat.role, seat.job) {
            return Err(Reason::Changed);
        }
    }
    let anchor = &fleet.members[&selection.anchor];
    if anchor.job & JOB_CREATOR == 0 && !warp::can_command(anchor) { return Err(Reason::Role); }
    let result = f();
    drop(st);
    Ok(result)
}
