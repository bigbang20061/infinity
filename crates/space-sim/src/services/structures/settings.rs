//! structureSettings for structureServices.py and marketsvc.py. Only online leaf
//! services on a published Upwell type participate; meta IDs are projections only.
use super::{Call, CallResult, Client};
use infinity_core::messages::structures as msg;
use infinity_service::{call::{CallError, notify_error, user_error}, structure_profiles::{
    AccessRequest, AccessSubject, Decision, SettingValue, evaluate, evaluate_batch, load_subject,
}};
use infinity_storage::{Executor, dao::structures::bindings::{StructureAccessContext, load_access_context}};
use marshal::Value;
use std::collections::BTreeMap;

fn setting(service: i64) -> Option<i64> {
    Some(match service {
        1 | 2 | 8 | 9 | 11 => 19,
        3 => 20,
        4 => 3,
        5 => 4,
        6 => 23,
        14 => 17,
        15 => 34,
        16 => 35,
        18 => 36,
        22..=24 => service + 7,
        31..=33 => 32,
        34 => 33,
        41 => 28,
        42 => 26,
        43 => 27,
        _ => return None,
    })
}

type Services = BTreeMap<i64, Option<SettingValue>>;

pub(super) async fn resolve_services_for_context(ex: &(impl Executor + ?Sized), subject: &AccessSubject,
    context: &StructureAccessContext, sde: &infinity_sde::Sde) -> Result<Services, CallError> {
    let mut services = Services::new();
    if !context.services_available { return Ok(services); }
    let Some(kind) = i32::try_from(context.type_id).ok().and_then(|id| sde.types.get(id))
        .filter(|t| t.published == Some(true) && t.category_id == Some(65)) else { return Ok(services); };
    let dockable = matches!(kind.group_id, Some(1657 | 1404 | 1406));
    let mut leaves = BTreeMap::new();
    for &service in &context.online_service_ids {
        let Some(setting_id) = setting(service) else { continue; };
        let supported = match service {
            15 => context.type_id == 35841,
            16 => context.type_id == 35840,
            18 => context.type_id == 81826,
            _ => dockable,
        };
        if supported { leaves.insert(service, AccessRequest {
            structure_id: context.structure_id, owner_corp_id: context.owner_corp_id,
            profile_id: context.profile_id, setting_id,
        }); }
    }
    let (ids, requests): (Vec<_>, Vec<_>) = leaves.into_iter().unzip();
    for (id, decision) in ids.into_iter().zip(evaluate_batch(ex, subject, &requests).await?) {
        if let Decision::Allowed { value } = decision {
            services.insert(id, value);
            let meta = match id { 22..=24 => 21, 31..=34 => 30, 41..=43 => 40, _ => continue };
            services.insert(meta, None);
            services.insert(20, None);
        }
    }
    Ok(services)
}

fn wire(value: Option<SettingValue>) -> Value { Value::Float(value.map_or(0.0, SettingValue::to_wire)) }

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    let list = match call.method {
        "CharacterGetServices" => true,
        "CharacterHasSetting" | "CharacterHasService" | "CharacterGetService" | "CharacterCheckService" => false,
        _ => return None,
    };
    let (structure, key) = match call.args {
        [Value::Int(id)] if list => (*id, 0),
        [Value::Int(id), Value::Int(key)] if !list => (*id, *key),
        _ => return Some(Err(notify_error(msg::INVALID_SETTING))),
    };
    let actor = c.session.int("charid").unwrap_or(0);
    let method = call.method;
    Some(async {
        let mut services = Services::new();
        if let Some(context) = load_access_context(&c.db, structure).await? {
            if let Some(subject) = load_subject(&c.db, actor).await? {
                if method == "CharacterHasSetting" {
                    let decision = evaluate(&c.db, &subject, context.owner_corp_id, context.profile_id, key).await?;
                    return Ok(Value::Bool(matches!(decision, Decision::Allowed { .. })));
                }
                services = resolve_services_for_context(&c.db, &subject, &context, &c.sde).await?;
            }
        }
        Ok(match method {
            "CharacterHasSetting" => Value::Bool(false),
            "CharacterHasService" => Value::Bool(services.contains_key(&key)),
            "CharacterGetService" => services.get(&key).copied().map_or(Value::None, wire),
            "CharacterCheckService" if !services.contains_key(&key) => return Err(user_error(msg::denial(setting(key)), vec![])),
            "CharacterCheckService" => Value::None,
            _ => Value::Dict(services.into_iter().map(|(id, value)| (Value::Int(id), wire(value))).collect()),
        })
    }.await)
}
