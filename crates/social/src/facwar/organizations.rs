//! Corporation/alliance militia applications, withdrawal and durable transitions.
//! Mirrors facWarSvc.py organization methods using game.fw_organization_enlistments
//! and game.jobs. Existing admission serializes membership; no polling or forced retirement.
//! Effective changes enqueue typed corporation publication even without online members.
use infinity_core::{consts::WARFARE_FACTIONS, messages::faction_warfare as text, time::filetime_ticks_from_seconds};
use infinity_service::{call::{db_err, notify_error, CallError}, corporation, outbox::Notifications};
use infinity_storage::{Executor, dao::{alliances, characters::members, corporations::registry, facwar::{enlistment, organizations as dao}, jobs}, jobs::Job};
use infinity_sde::Sde;
use super::membership::{self, MINIMUM_STANDING};
use crate::corps::runtime::GovernanceEffects;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerKind { Corporation, Alliance }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action { Join, Leave, WithdrawJoin, WithdrawLeave }
/// One durable scheduler job per organization application/departure.
pub const JOB_KIND: &str = "fw-organization-transition";
pub fn job_id(owner: i64) -> String { format!("fw-organization/{owner}") }

pub async fn status_in(ex: &(impl Executor + ?Sized), corporation: i64) -> Result<Option<dao::Organization>, CallError> {
    dao::for_corporation(ex, corporation).await.map_err(db_err)
}
pub(super) fn effective(row: &dao::Organization) -> Option<i64> {
    (row.status != dao::JOINING).then_some(row.faction_id)
}
pub async fn effective_faction_in(ex: &(impl Executor + ?Sized), corporation: i64) -> Result<Option<i64>, CallError> {
    Ok(status_in(ex, corporation).await?.as_ref().and_then(effective))
}
pub async fn effective_alliance_faction_in(ex: &(impl Executor + ?Sized), alliance: i64) -> Result<Option<i64>, CallError> {
    if !alliances::exists(ex, alliance).await.map_err(db_err)? { return Ok(None); }
    Ok(dao::get(ex, alliance).await.map_err(db_err)?.as_ref().and_then(effective))
}
async fn corporations(ex: &(impl Executor + ?Sized), owner: i64, kind: OwnerKind) -> Result<Vec<i64>, CallError> {
    Ok(match kind {
        OwnerKind::Corporation => vec![owner],
        OwnerKind::Alliance => alliances::members(ex, owner).await.map_err(db_err)?.into_iter().map(|row| row.corporation).collect(),
    })
}
async fn pilots(ex: &(impl Executor + ?Sized), owner: i64, kind: OwnerKind) -> Result<Vec<i64>, CallError> {
    alliances::pilots(ex, (kind == OwnerKind::Alliance).then_some(owner), (kind == OwnerKind::Corporation).then_some(owner)).await.map_err(db_err)
}
async fn admit_owner(ex: &(impl Executor + ?Sized), owner: i64, kind: OwnerKind, actor: Option<i64>) -> Result<(Vec<i64>, Vec<i64>), CallError> {
    let mut corps = corporations(ex, owner, kind).await?;
    corps.sort_unstable();
    let mut characters = pilots(ex, owner, kind).await?;
    characters.sort_unstable();
    if actor.is_some_and(|actor| !characters.contains(&actor)) { return Err(notify_error(text::MEMBERSHIP_CHANGED)); }
    let alliance = (kind == OwnerKind::Alliance).then_some(owner);
    if !registry::lock_admission(ex, alliance.as_slice(), &corps, &characters).await.map_err(db_err)? {
        return Err(notify_error(text::MEMBERSHIP_CHANGED));
    }
    let live = match kind {
        OwnerKind::Corporation => registry::corporation(ex, owner).await.map_err(db_err)?.is_some_and(|row| !row.deleted),
        OwnerKind::Alliance => alliances::exists(ex, owner).await.map_err(db_err)?,
    };
    let mut after_corps = corporations(ex, owner, kind).await?;
    after_corps.sort_unstable();
    let mut after_characters = pilots(ex, owner, kind).await?;
    after_characters.sort_unstable();
    if !live || corps != after_corps || characters != after_characters { return Err(notify_error(text::MEMBERSHIP_CHANGED)); }
    Ok((corps, characters))
}
async fn publish(ex: &(impl Executor + ?Sized), outbox: &mut impl Notifications, characters: &[i64]) -> Result<(), CallError> {
    for &character in characters {
        membership::notify_enlistment(outbox, character, membership::resolve_in(ex, character).await?);
    }
    Ok(())
}
fn publish_corporations(outbox: &mut impl GovernanceEffects, corps: &[i64], old: Option<i64>, new: Option<i64>) {
    if old != new {
        for &corp in corps { outbox.corporation_faction(corp, new); }
    }
}
async fn schedule(ex: &(impl Executor + ?Sized), row: &dao::Organization, now: i64) -> Result<(), CallError> {
    if let Some(due) = row.transition_at {
        jobs::schedule(ex, &Job { id: job_id(row.owner_id), kind: JOB_KIND.into(), due_at: due, payload: serde_json::json!({"owner": row.owner_id,"expected_due": due}).to_string() }, now).await.map_err(db_err)?;
    } else { jobs::cancel(ex, &job_id(row.owner_id)).await.map_err(db_err)?; }
    Ok(())
}
async fn eligibility(ex: &(impl Executor + ?Sized), sde: &Sde, policy: &crate::standings::policy::Policy, corps: &[i64], characters: &[i64], faction: i64, now: i64) -> Result<(), CallError> {
    if enlistment::any_direct(ex, characters).await.map_err(db_err)? { return Err(notify_error(text::DIRECT_MEMBER_CONFLICT)); }
    for &character in characters {
        if infinity_service::standings::standing(ex, character, faction).await? < infinity_config::game().facwar.minimum_member_standing { return Err(notify_error(text::MEMBER_STANDING)); }
    }
    for &corp in corps {
        let values = crate::standings::corporation::values(ex, sde, corp, policy, now).await?;
        if values.get(&faction).copied().unwrap_or(0.0) < MINIMUM_STANDING { return Err(notify_error(text::STANDING)); }
    }
    Ok(())
}

pub async fn change_in(ex: &(impl Executor + ?Sized), outbox: &mut impl GovernanceEffects, sde: &Sde, standing_policy: &crate::standings::policy::Policy, actor: i64, kind: OwnerKind, faction: i64, action: Action, now: i64) -> Result<(), CallError> {
    if !WARFARE_FACTIONS.contains(&faction) { return Err(notify_error(text::INVALID_FACTION)); }
    let before = members::organization(ex, actor).await.map_err(db_err)?.ok_or_else(|| notify_error(text::AUTHORITY))?;
    let owner = match kind { OwnerKind::Corporation => before.corporation_id, OwnerKind::Alliance => before.alliance_id.ok_or_else(|| notify_error(text::AUTHORITY))? };
    let (corps, characters) = admit_owner(ex, owner, kind, Some(actor)).await?;
    let current = members::organization(ex, actor).await.map_err(db_err)?.ok_or_else(|| notify_error(text::AUTHORITY))?;
    if current.corporation_id != before.corporation_id || current.alliance_id != before.alliance_id { return Err(notify_error(text::MEMBERSHIP_CHANGED)); }
    let authorized = match kind {
        OwnerKind::Corporation => current.alliance_id.is_none() && corporation::has(ex, actor, owner, infinity_core::consts::ROLE_DIRECTOR).await?,
        OwnerKind::Alliance => crate::alliances::executor_director(ex, actor, owner).await?,
    };
    if !authorized { return Err(notify_error(text::AUTHORITY)); }
    let previous = dao::get(ex, owner).await.map_err(db_err)?;
    let old_faction = previous.as_ref().and_then(effective);
    let due = now + filetime_ticks_from_seconds(infinity_config::game().facwar.transition_seconds);
    match action {
        Action::Join => {
            if previous.is_some() { return Err(notify_error(text::ORGANIZATION_CONFLICT)); }
            if kind == OwnerKind::Alliance {
                for &corp in &corps {
                    if dao::get(ex, corp).await.map_err(db_err)?.is_some() { return Err(notify_error(text::ORGANIZATION_CONFLICT)); }
                }
            }
            eligibility(ex, sde, standing_policy, &corps, &characters, faction, now).await?;
            let next = dao::Organization { owner_id: owner, corporation_id: (kind == OwnerKind::Corporation).then_some(owner), alliance_id: (kind == OwnerKind::Alliance).then_some(owner), faction_id: faction, status: dao::JOINING, start_date: now, transition_at: Some(due) };
            if !dao::insert(ex, &next).await.map_err(db_err)? { return Err(notify_error(text::TRANSITION_STATE)); }
            schedule(ex, &next, now).await?;
        }
        _ => {
            let previous = previous.filter(|row| row.faction_id == faction).ok_or_else(|| notify_error(text::TRANSITION_STATE))?;
            match action {
                Action::Leave if previous.status == dao::ACTIVE => {
                    let mut next = previous.clone(); next.status = dao::LEAVING; next.transition_at = Some(due);
                    if !dao::update(ex, &previous, &next).await.map_err(db_err)? { return Err(notify_error(text::TRANSITION_STATE)); }
                    schedule(ex, &next, now).await?;
                }
                Action::WithdrawJoin if previous.status == dao::JOINING => {
                    if !dao::delete(ex, &previous).await.map_err(db_err)? { return Err(notify_error(text::TRANSITION_STATE)); }
                    jobs::cancel(ex, &job_id(owner)).await.map_err(db_err)?;
                }
                Action::WithdrawLeave if previous.status == dao::LEAVING => {
                    let mut next = previous.clone(); next.status = dao::ACTIVE; next.transition_at = None;
                    if !dao::update(ex, &previous, &next).await.map_err(db_err)? { return Err(notify_error(text::TRANSITION_STATE)); }
                    schedule(ex, &next, now).await?;
                }
                _ => return Err(notify_error(text::TRANSITION_STATE)),
            }
        }
    }
    let new_faction = dao::get(ex, owner).await.map_err(db_err)?.as_ref().and_then(effective);
    publish_corporations(outbox, &corps, old_faction, new_faction);
    publish(ex, outbox, &characters).await
}

pub async fn transition_in(ex: &(impl Executor + ?Sized), outbox: &mut impl GovernanceEffects, owner: i64, expected_due: i64, now: i64) -> Result<(), CallError> {
    let Some(before) = dao::get(ex, owner).await.map_err(db_err)? else { return Ok(()); };
    if before.transition_at != Some(expected_due) || expected_due > now { return Ok(()); }
    let kind = if before.alliance_id.is_some() { OwnerKind::Alliance } else { OwnerKind::Corporation };
    let (corps, characters) = admit_owner(ex, owner, kind, None).await?;
    let Some(previous) = dao::get(ex, owner).await.map_err(db_err)? else { return Ok(()); };
    if previous.transition_at != Some(expected_due) || previous.faction_id != before.faction_id || previous.status != before.status { return Ok(()); }
    if previous.status == dao::JOINING {
        if enlistment::any_direct(ex, &characters).await.map_err(db_err)? { return Err(notify_error(text::DIRECT_MEMBER_CONFLICT)); }
        let mut next = previous.clone(); next.status = dao::ACTIVE; next.start_date = expected_due; next.transition_at = None;
        if !dao::update(ex, &previous, &next).await.map_err(db_err)? { return Err(notify_error(text::TRANSITION_STATE)); }
    } else if previous.status == dao::LEAVING {
        if !dao::delete(ex, &previous).await.map_err(db_err)? { return Err(notify_error(text::TRANSITION_STATE)); }
    } else { return Ok(()); }
    let new_faction = dao::get(ex, owner).await.map_err(db_err)?.as_ref().and_then(effective);
    publish_corporations(outbox, &corps, effective(&previous), new_faction);
    publish(ex, outbox, &characters).await
}

/// Called under the existing corporation/alliance membership transaction admission.
pub(crate) async fn check_alliance_destination(ex: &(impl Executor + ?Sized), corporation: i64, alliance: i64) -> Result<(), CallError> {
    if dao::get(ex, corporation).await.map_err(db_err)?.is_some() { return Err(notify_error(text::ORGANIZATION_CONFLICT)); }
    if dao::get(ex, alliance).await.map_err(db_err)?.is_some() {
        let characters = members::active_ids(ex, corporation).await.map_err(db_err)?;
        if enlistment::any_direct(ex, &characters).await.map_err(db_err)? { return Err(notify_error(text::DIRECT_MEMBER_CONFLICT)); }
    }
    Ok(())
}
/// Parent retirement cancels its deadline before the parent can disappear.
pub(crate) async fn retire_in(ex: &(impl Executor + ?Sized), outbox: &mut impl GovernanceEffects, owner: i64) -> Result<(), CallError> {
    if let Some(previous) = dao::get(ex, owner).await.map_err(db_err)? {
        let kind = if previous.alliance_id.is_some() { OwnerKind::Alliance } else { OwnerKind::Corporation };
        let corps = corporations(ex, owner, kind).await?;
        let characters = pilots(ex, owner, kind).await?;
        if !dao::delete(ex, &previous).await.map_err(db_err)? { return Err(notify_error(text::TRANSITION_STATE)); }
        publish_corporations(outbox, &corps, effective(&previous), None);
        publish(ex, outbox, &characters).await?;
    }
    jobs::cancel(ex, &job_id(owner)).await.map_err(db_err)?;
    Ok(())
}
