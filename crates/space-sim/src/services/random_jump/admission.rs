//! Fleet cohort selection and live admission for both filament stages.
//! Mirrors randomJump validation and the explicit fleet consent setting. Fleet
//! seats, actor membership generations and real fitted cargo capacities are
//! captured once per boundary. The actor checks force fields at selection and
//! again before each commit, including ships admitted by the tower. Tether is
//! unsupported. No recurring database work is performed.
use infinity_core::{consts::{CATEGORY_SHIP, FLAG_CARGO, GROUP_CAPSULE, FILETIME_SECOND, FILETIME_UNIX_EPOCH}, time::filetime_now};
use infinity_service::call::db_err;
use infinity_storage::{Executor, dao::characters::{settings, profile}};
use crate::{space::{self, System}, services::{fleets, inventory::{hold_storage::HoldCapacity, holds::CapacityLimit}, crimewatch}};
use super::*;

/// abyss/common/constants.py deployment exclusion list and distance in metres.
const PROXIMITY_LIST: i64 = 50;
const PROXIMITY_RANGE: f64 = 1_000_000.0;
/// charMgr opaque opt-in key read by fleet random-jump consumers.
const CONSENT: &str = "agreeFleetRandomJumpEnabled";

pub(super) fn fleet_error(reason: fleets::random_jump::Reason, character: i64) -> CallError {
    match reason {
        fleets::random_jump::Reason::NotInFleet => failure(Code::ShipNotInFleet, []),
        fleets::random_jump::Reason::Role => failure(Code::FleetRolesNeeded, []),
        fleets::random_jump::Reason::Changed => failure(Code::InvalidFleet, [character]),
    }
}

pub(super) fn fleet_commit<T>(selection: Option<&fleets::random_jump::Selection>, members: &[Member],
    f: impl FnOnce() -> Result<T, CallError>) -> Result<T, CallError> {
    if let Some(selection) = selection {
        let expected: Vec<_> = members.iter().map(|member| member.expected.clone()).collect();
        fleets::random_jump::commit(selection, &expected, f).map_err(|reason| fleet_error(reason, expected[0].character_id))?
    } else { f() }
}

pub(super) async fn select(c: &Client, anchor: &OnlineSession, attributes: &Attributes)
    -> Result<(Option<fleets::random_jump::Selection>, Vec<Member>), CallError> {
    let character = anchor.character_id;
    let source = anchor.system_id.ok_or_else(|| failure(Code::ShipIsDocked, [character]))?;
    let ship = anchor.ship_id.ok_or_else(|| failure(Code::ShipNotFound, []))?;
    // Exordium's explicit new-player qualification is the solo exception.
    let (selection, candidates) = if attributes.highsec_only {
        (None, vec![anchor.clone()])
    } else {
        let (selection, candidates) = fleets::random_jump::snapshot(character, anchor.session_id)
            .map_err(|reason| fleet_error(reason, character))?;
        let candidates = candidates.into_iter().filter_map(|(id, session)| c.world.online_session(id)
            .filter(|online| online.session_id == session && online.system_id == Some(source) && online.station_id.is_none())).collect();
        (Some(selection), candidates)
    };
    let radius = attributes.radius_m;
    let members = c.world.with(source, move |s| {
        let position = s.sample_position(ship).ok_or_else(|| failure(Code::ShipNotFound, []))?;
        let mut members = Vec::new();
        for expected in candidates {
            let Some(ball) = s.pilot_ball(expected.character_id) else { continue };
            if space::dist(position, ball.position_at(s.now_ms())) > radius { continue; }
            let incarnation = s.combat_membership_generation(ball.id).ok_or_else(|| failure(Code::ShipNotFound, []))?;
            members.push(Member { expected, incarnation });
        }
        members.sort_unstable_by_key(|member| (member.expected.character_id != character, member.expected.character_id));
        check_fields(s, &members)?;
        Ok::<_, CallError>(members)
    }).await.ok_or_else(unavailable)??;
    if !members.iter().any(|member| member.expected == *anchor) { return Err(failure(Code::ShipNotFound, [])); }
    if members.len() as i64 > attributes.max_ships { return Err(failure(Code::TooManyInFleet, [attributes.max_ships])); }
    Ok((selection, members))
}

/// Refuse the cohort, never trim it. Report each affected pilot once even
/// when the tower is also on the deployment proximity list.
pub(super) fn check_fields(s: &System, members: &[Member]) -> Result<(), CallError> {
    let mut errors = Vec::new();
    for member in members {
        let character = member.expected.character_id;
        if s.pilot_ball(character).is_some_and(|ship| s.inside_force_field_ball(ship.id).is_some()) {
            errors.push(error::entry(Code::ShipInForceField, [Argument::Integer(character)]));
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(error::refusal(errors)) }
}

/// Validate persistent boundary facts once, after stage-two clients are Ready.
pub(super) async fn boundary(c: &Client, members: &[Member], attributes: &Attributes) -> Result<(), CallError> {
    let mut errors = Vec::new();
    let anchor = members[0].expected.character_id;
    let now = filetime_now();
    for member in members {
        let expected = &member.expected;
        let character = expected.character_id;
        if c.world.online_session(character).as_ref() != Some(expected)
            || !c.world.ship_change_ready(character, expected.session_id, now) {
            errors.push(error::entry(Code::SessionChangeInProgress, [Argument::Integer(character)]));
        }
        if character != anchor && !settings::get(&c.db, character, CONSENT).await.map_err(db_err)?
            .is_some_and(|setting| setting.value == b"1") {
            errors.push(error::entry(Code::FleetMembersNotAgree, [Argument::Integer(character)]));
        }
        let timers = crimewatch::control::snapshot(&c.db, character).await?;
        if timers.pvp.is_some() { errors.push(error::entry(Code::PvpTimerActive, [Argument::Integer(character)])); }
        if infinity_config::game().random_jump.block_safety_green && timers.safety == crimewatch::control::SafetyLevel::Full {
            errors.push(error::entry(Code::SafetyEngaged, [Argument::Integer(character)]));
        }
        if let Some(limit) = attributes.sp_limit {
            // The shared timeline includes partial training through this instant,
            // but its trained total excludes every expert-system virtual grant.
            let points = c.db.transaction(|tx, _: &mut ()| {
                let sde = c.sde.clone();
                Box::pin(async move {
                    infinity_storage::dao::characters::selection::lock_character(tx, character).await.map_err(db_err)?;
                    infinity_social::skills::timeline::plan_tx(tx, &sde, character, now).await?.trained_points()
                })
            }, |points, ()| async move { Ok::<_, CallError>(points) }).await?;
            if points > limit {
                errors.push(error::entry(Code::CharacterSpLimit, [Argument::Integer(character)]));
            }
        }
        if let Some(age) = attributes.age_limit_ticks {
            let profile = profile::private_info(&c.db, character, character, FILETIME_SECOND, FILETIME_UNIX_EPOCH)
                .await.map_err(db_err)?.ok_or_else(|| failure(Code::ShipNotFound, []))?;
            if now - profile.created >= age {
                errors.push(error::entry(Code::CharacterAgeLimit, [Argument::Integer(character)]));
            }
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(error::refusal(errors)) }
}

/// One final actor turn checks every frozen ship, not a newly selected subset.
/// Phase-one range is relative to the initiating ship; phase two to the trace.
pub(super) fn live(s: &mut System, sde: &infinity_sde::Sde, members: &[Member], attributes: &Attributes,
    origin: infinity_core::vector::V3, trace: Option<i64>) -> Result<Vec<HoldCapacity>, CallError> {
    let mut errors = Vec::new();
    let mut capacities = Vec::with_capacity(members.len());
    if trace.is_some_and(|id| s.ball(id).is_none_or(|ball| !ball.slim.iter().any(|(key, value)|
        *key == "component_activate" && value.items().and_then(|values| values.first()).is_some_and(|value| matches!(value, Value::Bool(true)))))) {
        return Err(unavailable());
    }
    check_fields(s, members)?;
    for member in members {
        let expected = &member.expected;
        let character = expected.character_id;
        let mut push = |code| errors.push(match code {
            Code::ShipNotFound | Code::ProximityToGlobalWarpDisruptor => error::entry(code, []),
            _ => error::entry(code, [Argument::Integer(character)]),
        });
        if !s.combat_session_current(character, Some(expected)) {
            push(Code::SessionChangeInProgress);
            continue;
        }
        if crimewatch::pvp::deadline(character).is_some() { push(Code::PvpTimerActive); }
        if infinity_config::game().random_jump.block_safety_green {
            match crimewatch::safety::current(character) {
                Ok(crimewatch::control::SafetyLevel::Full) => push(Code::SafetyEngaged),
                Ok(_) => {}
                Err(_) => { push(Code::SessionChangeInProgress); continue; }
            }
        }
        let Some(ship) = expected.ship_id else { push(Code::ShipNotFound); continue };
        let Some(ball) = s.sampled_ball(ship).filter(|ball| ball.char_id == Some(character) && ball.owner_id == character
            && s.pilot_ball(character).is_some_and(|pilot| pilot.id == ship)) else { push(Code::ShipNotFound); continue };
        if s.combat_membership_generation(ship) != Some(member.incarnation)
            || s.persistent_generation(ship) != Some(member.incarnation)
            || s.combat_phase(ship) != Some(space::combat::CombatPhase::Live) { push(Code::ShipNotFound); continue; }
        let ty = sde.types.get(ball.type_id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("live ship type missing")))?;
        if ty.category_id != Some(CATEGORY_SHIP) || ty.group_id == Some(GROUP_CAPSULE)
            || sde.typelists.contains(infinity_sde::typelists::INVALID_SHIP_GROUPS_FOR_RANDOM_JUMP, ty.type_id, ty.group_id, ty.category_id) {
            push(Code::InvalidShipType);
        }
        if ball.is_warping() { push(Code::ShipInWarp); }
        if ball.cloak != 0 { push(Code::ShipIsCloaked); }
        if ball.cloak_until > filetime_now() { push(Code::ShipIsInvulnerable); }
        if ball.slim.iter().any(|(key, value)| *key == "selfDestructTime" && !matches!(value, Value::None)) { push(Code::ShipIsSelfDestructing); }
        if s.dungeon_restricts_deployment(ball.pos) { push(Code::ShipInDungeon); }
        if s.interdicted(ship) || s.ess_restricted(ship) { push(Code::ProximityToGlobalWarpDisruptor); }
        let Some((scrambled, capacity)) = s.with_combat_fit(ship, |fit, key, _| (
            fit.dogma.value(key, infinity_core::consts::dogma::ATTR_GATE_SCRAMBLE_STATUS) > 0.0
                || fit.dogma.value(key, infinity_core::consts::dogma::ATTR_DISALLOW_DRIVE_JUMPING) > 0.0,
            HoldCapacity::capture(fit, FLAG_CARGO),
        )) else { push(Code::ShipNotFound); continue };
        if scrambled { push(Code::ShipIsWarpScrambled); }
        let capacity = capacity?;
        for module in [
            crate::services::effects::active_cycle::blocking_jump_module_type(s, ship)?,
            space::sovereignty::links::blocking_module_type(s, ship)?,
        ].into_iter().flatten() {
            errors.push(error::entry(Code::DisableModuleBeforeJumping, [Argument::Integer(character), Argument::Integer(i64::from(module))]));
        }
        if space::dist(origin, ball.pos) > attributes.radius_m {
            errors.push(error::entry(Code::FleetMemberNotInRange, [Argument::Integer(character), Argument::Float(attributes.radius_m)]));
        }
        for target in s.balls().filter(|target| target.id != ship && Some(target.id) != trace) {
            if sde.types.get(target.type_id).is_some_and(|ty| sde.typelists.contains(PROXIMITY_LIST, ty.type_id, ty.group_id, ty.category_id))
                && space::dist(ball.pos, target.position_at(s.now_ms())) <= PROXIMITY_RANGE {
                errors.push(error::entry(Code::ProximityRestriction, [Argument::Integer(i64::from(target.type_id)), Argument::Integer(character)]));
            }
        }
        capacities.push(capacity);
    }
    if errors.is_empty() { Ok(capacities) } else { Err(error::refusal(errors)) }
}

/// Cargo is checked after pending recurring quantities have been settled in the
/// owning transaction. The same fitted capacity owner enforces GM cargo policy.
pub(super) async fn cargo_in(ex: &(impl Executor + ?Sized), sde: &infinity_sde::Sde,
    members: &[Member], capacities: &[HoldCapacity]) -> Result<(), CallError> {
    let mut errors = Vec::new();
    for (member, capacity) in members.iter().zip(capacities) {
        let room = crate::services::inventory::hold_storage::room(ex, sde, member.expected.character_id, capacity).await?;
        if matches!(room.capacity, CapacityLimit::Finite(limit) if room.used > limit) {
            errors.push(error::entry(Code::OverloadedCargo, [Argument::Integer(member.expected.character_id)]));
        }
    }
    if errors.is_empty() { Ok(()) } else { Err(error::refusal(errors)) }
}
