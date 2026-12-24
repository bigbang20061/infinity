//! One indexed batch for all requested owner/profile/setting triples. Instance
//! IDs identify caller results; the caller supplies authoritative bindings.
use super::{AccessSubject, Decision, SettingValue, spec};
use crate::{access_groups::{ADMIN, MEMBER}, call::CallError};
use infinity_storage::{Executor, dao::structures::profiles::evaluation::{self, Match}};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug)]
pub struct AccessRequest {
    pub structure_id: i64,
    pub owner_corp_id: i64,
    pub profile_id: i64,
    pub setting_id: i64,
}

type Key = (i64, i64, i64);
impl AccessRequest {
    fn key(&self) -> Key { (self.owner_corp_id, self.profile_id, self.setting_id) }
}

pub async fn evaluate(ex: &(impl Executor + ?Sized), subject: &AccessSubject, owner_corp_id: i64,
    profile_id: i64, setting_id: i64) -> Result<Decision, CallError> {
    let request = AccessRequest { structure_id: 0, owner_corp_id, profile_id, setting_id };
    Ok(evaluate_batch(ex, subject, &[request]).await?[0])
}

pub async fn evaluate_batch(ex: &(impl Executor + ?Sized), subject: &AccessSubject,
    requests: &[AccessRequest]) -> Result<Vec<Decision>, CallError> {
    if requests.is_empty() { return Ok(Vec::new()); }
    let mut keys: Vec<_> = requests.iter().map(AccessRequest::key).collect();
    keys.sort_unstable();
    keys.dedup();
    let entities: Vec<_> = subject.entities().collect();
    let rows = evaluation::matches(ex, &keys, &entities).await?;
    decisions(subject, requests, &rows)
}

pub(super) fn decisions(subject: &AccessSubject, requests: &[AccessRequest], rows: &[Match]) -> Result<Vec<Decision>, CallError> {
    let mut allowed: BTreeMap<Key, Option<SettingValue>> = BTreeMap::new();
    let mut members = Vec::new();
    for group in rows.chunk_by(|a, b| a.group_id == b.group_id) {
        // Each mapping joins the same subject rows. Resolve just the first.
        let mut mappings = group.chunk_by(|a, b| a.profile_id == b.profile_id && a.setting_id == b.setting_id);
        let Some(first) = mappings.next() else { continue; };
        members.clear();
        members.extend(first.iter().filter_map(|r| r.member.clone()));
        if !(MEMBER..=ADMIN).contains(&subject.resolve(group[0].creator_id, &members)) { continue; }
        for mapping in std::iter::once(first).chain(mappings) {
            let row = &mapping[0];
            let key = (row.owner_corp_id, row.profile_id, row.setting_id);
            let value = spec::from_storage(row.setting_id, row.value.as_deref())?;
            allowed.entry(key).and_modify(|old| *old = (*old).min(value)).or_insert(value);
        }
    }
    Ok(requests.iter().map(|r| match allowed.get(&r.key()) {
        Some(&value) => Decision::Allowed { value },
        None => Decision::Denied,
    }).collect())
}

pub async fn dockable_profile_ids(ex: &(impl Executor + ?Sized), subject: &AccessSubject,
    candidates: &[(i64, i64)]) -> Result<BTreeSet<i64>, CallError> {
    let requests: Vec<_> = candidates.iter().map(|&(owner_corp_id, profile_id)| AccessRequest {
        structure_id: 0, owner_corp_id, profile_id, setting_id: spec::DOCK,
    }).collect();
    let decisions = evaluate_batch(ex, subject, &requests).await?;
    Ok(requests.iter().zip(decisions).filter_map(|(request, result)| {
        matches!(result, Decision::Allowed { .. }).then_some(request.profile_id)
    }).collect())
}

pub use dockable_profile_ids as visible_profile_ids;
