//! Live map overlays for corporation presence, agent access and cynosural fields.
//! Mirrors mapFilterCorpMembers.py, mapFilterMyAgents.py and mapFilterCynosuralFields.py.
//! Presence and permitted beacon generations come from existing runtime state;
//! standings use the shared persisted NPC-standing rows. The client applies skill
//! bonuses in eveCfg.CanUseAgent after multiplying rank by the standing limit.
//! No offline corporation roster or covert-field position is disclosed.
use super::map::{selected, visits_request};
use crate::client::Client;
use infinity_service::{call::{Call, CallResult}, values::{keyval, rowset}};
use marshal::Value;
use std::collections::BTreeMap;

pub(super) async fn read(c: &Client, call: &Call<'_>) -> CallResult {
    visits_request(call)?;
    let me = selected(c.session.int("charid"))?;
    match call.method {
        "GetMyExtraMapInfo" => {
            let Some(corporation) = c.session.int("corpid").filter(|id| *id > 0 && c.sde.npc_corporations.get(*id).is_none()) else { return Ok(Value::list([])); };
            let mut members = c.world.online_sessions();
            members.retain(|session| session.corporation_id == Some(corporation) && session.system_id.is_some_and(|id| c.sde.map.system(id).is_some()));
            members.sort_unstable_by_key(|session| session.character_id);
            Ok(Value::list(members.into_iter().map(|session| keyval([
                ("characterID", Value::Int(session.character_id)), ("locationID", Value::Int(session.system_id.unwrap_or_default())),
            ]))))
        }
        "GetMyExtraMapInfoAgents" => {
            let rows = infinity_storage::dao::characters::standings::list(&c.db, me).await?;
            Ok(rowset(&["fromID", "rank"], rows.into_iter().map(|row| {
                vec![Value::Int(row.from_id), Value::Float(row.standing / infinity_social::standings::STANDING_LIMIT)]
            }).collect()))
        }
        "GetBeaconCount" => {
            let mut systems = BTreeMap::<i64, Vec<(i64, Option<i64>)>>::new();
            for (system, field) in crate::services::fleets::module_beacons::map_fields(me) {
                systems.entry(system).or_default().push((field, None));
            }
            for (system, item, deployment) in crate::services::fleets::deployable_beacons::map_fields(me) {
                systems.entry(system).or_default().push((item, Some(deployment)));
            }
            let mut counts = Vec::new();
            for (system, fields) in systems {
                if !c.sde.map.is_public_system(system) { continue; }
                let count = c.world.with(system, move |actor| fields.into_iter().filter(|(item, deployment)| {
                    match deployment {
                        Some(deployment) => actor.jump_beacon(*item, *deployment).is_some_and(|(kind, _)| kind == infinity_sde::space_components::cyno::TYPE_MOBILE_CYNOSURAL_BEACON),
                        None => actor.ball(*item).is_some_and(|ball| ball.global),
                    }
                }).fold(0_i64, |count, _| count + 1)).await.unwrap_or_default();
                if count > 0 { counts.push((Value::Int(system), Value::Int(count))); }
            }
            Ok(Value::Dict(counts))
        }
        _ => unreachable!(),
    }
}
