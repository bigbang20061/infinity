//! structureProfiles management. Lock admission before reading effective title roles,
//! then lock the owning profile before settings, references and bindings.
use super::{AccessChange, Client, Call, CallResult};
use crate::db::outbox::{Outbox, dispatch_world};
use infinity_core::{consts::ROLE_STATION_MANAGER, messages::{self, structures as msg}};
use infinity_service::{call::{CallError, notify_error, user_error}, corporation, values::keyval,
    structure_profiles::{SettingValue, lock_binding, spec}};
use infinity_storage::{Executor, dao::{characters::roles, corporations::registry,
    structures::{bindings, profiles::{self, settings::{self, Setting}}}}};
use marshal::Value;
use std::{collections::{BTreeMap, BTreeSet}, sync::Arc};
mod decode;
use decode::{Action, Request};

fn binding_error() -> CallError { notify_error(msg::INVALID_BINDING) }
fn invalid() -> CallError { notify_error(msg::INVALID_SETTING) }

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    let request = match decode::decode(call) {
        Ok(request) => Arc::new(request?),
        Err(error) => return Some(Err(error)),
    };
    let corp = c.session.int("corpid").unwrap_or(0);
    let actor = c.session.int("charid").unwrap_or(0);
    if call.bound || call.bind_params.is_some() { return Some(Err(binding_error())); }
    let world = &c.world;
    Some(c.db.transaction(|tx, outbox: &mut Outbox| {
        let request = request.clone();
        let audience = Arc::clone(world);
        Box::pin(async move {
            let denied = || notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION);
            let player = corporation::is_player_corp(corp);
            if player && !registry::lock_admission(tx, &[], &[corp], &[actor]).await? { return Err(denied()); }
            let authority = corporation::load(tx, actor).await?.filter(|a| a.corporation == corp && corp > 0).ok_or_else(denied)?;
            if !player && matches!(*request, Request::List) { return Ok(Value::List(vec![])); }
            if !player || !corporation::allows(&authority, corp, ROLE_STATION_MANAGER) { return Err(denied()); }
            match request.as_ref() {
                Request::List => {
                    lock_binding(tx, corp, None, false).await?;
                    Ok(Value::List(profiles::list(tx, corp).await?.into_iter().map(|p| keyval([
                        ("profileID", Value::Int(p.profile_id)), ("name", Value::unicode(p.name)),
                        ("description", Value::unicode(p.description)), ("isDefault", Value::Bool(p.is_default)),
                    ])).collect()))
                }
                Request::Create(name, desc) => {
                    lock_binding(tx, corp, None, false).await?;
                    Ok(Value::Int(profiles::create(tx, corp, name, desc).await?))
                }
                Request::Existing(id, action) => {
                    let profile = profiles::lock(tx, corp, *id).await?.ok_or_else(binding_error)?;
                    apply(tx, outbox, &audience, actor, corp, profile, action).await
                }
            }
        })
    }, |value, outbox| std::future::ready(dispatch_world(value, outbox, world))).await)
}

fn encode(rows: Vec<Setting>) -> CallResult {
    let mut result = BTreeMap::<i64, Vec<Value>>::new();
    for row in rows {
        let value = spec::from_storage(row.setting_id, row.value.as_deref())?.map_or(0.0, SettingValue::to_wire);
        result.entry(row.setting_id).or_default().push(keyval([
            ("groupID", Value::Int(row.group_id)), ("value", Value::Float(value)),
        ]));
    }
    Ok(Value::Dict(result.into_iter().map(|(id, rows)| (Value::Int(id), Value::List(rows))).collect()))
}

async fn apply(tx: &(impl Executor + ?Sized), outbox: &mut Outbox, world: &crate::space::World,
    actor: i64, corp: i64, profile: profiles::Profile, action: &Action) -> CallResult {
    let id = profile.profile_id;
    let changed = match action {
        Action::Read => return encode(settings::list(tx, id).await?),
        Action::Update(name, desc) => profiles::update(tx, corp, id, name, desc).await?,
        Action::Duplicate => {
            let copy = profiles::create(tx, corp, &msg::copied_name(&profile.name), &profile.description).await?;
            settings::copy(tx, id, copy).await?;
            return Ok(Value::Int(copy));
        }
        Action::Default => profiles::set_default(tx, corp, id).await?,
        Action::Delete => {
            let count = bindings::count_by_profile(tx, corp, id).await?;
            if count > 0 { return Err(user_error(msg::MSG_IN_USE, vec![("numStructures".into(), Value::Int(count))])); }
            if profile.is_default { return Err(notify_error(msg::DEFAULT_PROTECTED)); }
            profiles::delete(tx, corp, id).await?
        }
        Action::Save(rows) => {
            let old = settings::list(tx, id).await?;
            if !settings::replace(tx, id, rows).await? { return Err(invalid()); }
            let audience: Vec<_> = world.online_sessions().into_iter()
                .filter(|s| s.corporation_id == Some(corp) && s.character_id != actor).map(|s| s.character_id).collect();
            if !audience.is_empty() {
                for a in roles::authorities(tx, &audience).await? {
                    if corporation::allows(&a, corp, ROLE_STATION_MANAGER) {
                        outbox.notify_pilot(a.character, "OnProfileSettingsChange", vec![Value::List(vec![Value::Int(id)])]);
                    }
                }
            }
            let affected = bindings::list_by_profiles(tx, &[id]).await?;
            if !affected.is_empty() {
                let docking = old.iter().chain(rows).any(|s| s.setting_id == spec::DOCK);
                let profiles = if docking { BTreeSet::from([id]) } else { BTreeSet::new() };
                outbox.structure_access(AccessChange::new(&affected, &profiles));
            }
            true
        }
        Action::Assign(ids) => {
            let mut assigned = bindings::assign_profile(tx, corp, ids, id).await?;
            assigned.sort_unstable();
            if &assigned != ids { return Err(binding_error()); }
            let mut affected = bindings::list_by_profiles(tx, &[id]).await?;
            affected.retain(|a| ids.binary_search(&a.structure_id).is_ok());
            outbox.structure_access(AccessChange::new(&affected, &BTreeSet::from([id])));
            for session in world.online_sessions().into_iter().filter(|s| s.corporation_id == Some(corp)) {
                outbox.notify_pilot(session.character_id, "OnCorporationStructuresUpdated", vec![]);
            }
            true
        }
    };
    if !changed { return Err(binding_error()); }
    Ok(Value::None)
}
