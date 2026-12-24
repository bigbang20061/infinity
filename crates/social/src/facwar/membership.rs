//! Direct militia enlistment, effective affiliation and retirement cooldown.
//! Mirrors fwEnlistmentSvc.py; reads game enlistments and existing character/org
//! membership under canonical admission. Legacy NPC militia job transfers are not supported.
use infinity_core::{consts::{FILETIME_DAY, WARFARE_FACTIONS}, messages::faction_warfare as text};
use infinity_sde::Sde;
use infinity_service::{call::{db_err, notify_error, CallError}, outbox::Notifications};
use infinity_storage::{Executor, dao::{characters::{members, ship}, corporations::{enlistment as whitelist, registry}, facwar::enlistment as dao, jobs}, jobs::Job};
use marshal::Value;

/// Client facwarCommon.GetRequiredStandingToJoinMilitia for all six militias.
pub(super) const MINIMUM_STANDING: f64 = -0.0001;
/// Durable personal retirement deadline, as checked by fwEnlistmentSvc.
pub const JOB_KIND: &str = "fw-direct-cooldown";
pub fn job_id(character: i64) -> String { format!("fw-direct-cooldown/{character}") }
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Enlistment {
    pub faction_id: Option<i64>, pub direct_faction_id: Option<i64>,
    pub corp_faction_id: Option<i64>, pub cooldown_until: i64,
}

pub async fn resolve_in(ex: &(impl Executor + ?Sized), character: i64) -> Result<Enlistment, CallError> {
    let direct = dao::get(ex, character).await.map_err(db_err)?;
    let organization = match members::organization(ex, character).await.map_err(db_err)? {
        Some(owner) => super::organizations::status_in(ex, owner.corporation_id).await?,
        None => None,
    };
    let direct_faction_id = direct.and_then(|row| row.direct_faction_id);
    let corp_faction_id = organization.as_ref().map(|row| row.faction_id);
    let effective = organization.as_ref().and_then(super::organizations::effective);
    Ok(Enlistment { faction_id: effective.or(direct_faction_id), direct_faction_id, corp_faction_id, cooldown_until: direct.map_or(0, |row| row.cooldown_until) })
}

pub fn notify_enlistment(outbox: &mut impl Notifications, character: i64, state: Enlistment) {
    outbox.notify_pilot(character, "__session", vec![Value::tuple([Value::str("warfactionid"), state.faction_id.map(Value::Int).unwrap_or(Value::None)])]);
    notify_state(outbox, character, state);
}
/// Lifecycle owners append the faction to their richer existing session payload first.
pub(crate) fn notify_state(outbox: &mut impl Notifications, character: i64, state: Enlistment) {
    outbox.notify_pilot(character, "OnEnlistmentStateUpdated", [state.faction_id, state.direct_faction_id, state.corp_faction_id].into_iter().map(|id| id.map(Value::Int).unwrap_or(Value::None)).collect());
}

async fn admit(ex: &(impl Executor + ?Sized), character: i64) -> Result<ship::Location, CallError> {
    let before = members::organization(ex, character).await.map_err(db_err)?.ok_or_else(|| notify_error(text::MEMBERSHIP_CHANGED))?;
    if !registry::lock_admission(ex, before.alliance_id.as_slice(), &[before.corporation_id], &[character]).await.map_err(db_err)? {
        return Err(notify_error(text::MEMBERSHIP_CHANGED));
    }
    let current = ship::current(ex, character).await.map_err(db_err)?.ok_or_else(|| notify_error(text::MEMBERSHIP_CHANGED))?;
    if current.corporation != before.corporation_id || current.alliance != before.alliance_id { return Err(notify_error(text::MEMBERSHIP_CHANGED)); }
    Ok(current)
}

pub async fn direct_join_in(ex: &(impl Executor + ?Sized), outbox: &mut impl Notifications, sde: &Sde, character: i64, faction: i64, now: i64) -> Result<Enlistment, CallError> {
    if !WARFARE_FACTIONS.contains(&faction) { return Err(notify_error(text::INVALID_FACTION)); }
    let current = admit(ex, character).await?;
    let state = resolve_in(ex, character).await?;
    if state.direct_faction_id.is_some() || state.corp_faction_id.is_some() { return Err(notify_error(text::DIRECT_CONFLICT)); }
    if state.cooldown_until > now { return Err(notify_error(text::COOLDOWN)); }
    if infinity_service::corporation::is_player_corp(current.corporation)
        && !whitelist::allowed(ex, current.corporation).await.map_err(db_err)?.contains(&faction) { return Err(notify_error(text::WHITELIST)); }
    let station = current.station.ok_or_else(|| notify_error(text::STATION))?;
    if !sde.facwar.can_enlist_at_station(&sde.map, &sde.npc_corporations, station, faction) { return Err(notify_error(text::STATION)); }
    if infinity_service::standings::standing(ex, character, faction).await? < MINIMUM_STANDING { return Err(notify_error(text::STANDING)); }
    if !dao::join(ex, character, faction, now).await.map_err(db_err)? { return Err(notify_error(text::DIRECT_CONFLICT)); }
    jobs::cancel(ex, &job_id(character)).await.map_err(db_err)?;
    let state = Enlistment { faction_id: Some(faction), direct_faction_id: Some(faction), corp_faction_id: None, cooldown_until: 0 };
    notify_enlistment(outbox, character, state);
    Ok(state)
}

pub async fn direct_leave_in(ex: &(impl Executor + ?Sized), outbox: &mut impl Notifications, character: i64, now: i64) -> Result<Enlistment, CallError> {
    admit(ex, character).await?;
    let state = resolve_in(ex, character).await?;
    let faction = state.direct_faction_id.ok_or_else(|| notify_error(text::NOT_ENLISTED))?;
    let due = now + FILETIME_DAY;
    if !dao::leave(ex, character, faction, due).await.map_err(db_err)? { return Err(notify_error(text::NOT_ENLISTED)); }
    jobs::schedule(ex, &Job { id: job_id(character), kind: JOB_KIND.into(), due_at: due, payload: serde_json::json!({"character": character, "expected_due": due}).to_string() }, now).await.map_err(db_err)?;
    let state = resolve_in(ex, character).await?;
    notify_enlistment(outbox, character, state);
    Ok(state)
}

pub async fn clear_cooldown_in(ex: &(impl Executor + ?Sized), outbox: &mut impl Notifications, character: i64, expected_due: i64, now: i64) -> Result<(), CallError> {
    if dao::clear_cooldown(ex, character, expected_due, now).await.map_err(db_err)? {
        outbox.notify_pilot(character, "OnEnlistmentCooldownCleared", vec![]);
    }
    Ok(())
}

/// Existing membership transactions already hold the union admission locks.
pub(crate) async fn check_corporation_destination(ex: &(impl Executor + ?Sized), character: i64, corporation: i64) -> Result<(), CallError> {
    if super::organizations::status_in(ex, corporation).await?.is_some()
        && dao::get(ex, character).await.map_err(db_err)?.is_some_and(|row| row.direct_faction_id.is_some()) { return Err(notify_error(text::DIRECT_MEMBER_CONFLICT)); }
    Ok(())
}
