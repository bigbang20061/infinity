//! Direct enlistment transport for fwEnlistmentSvc.py.
//! All admission and notices belong to the lower membership authority.
//! Legacy NPC militia employment is not handled here.
use crate::{client::Client, db::outbox::{Outbox, dispatch_world}};
use infinity_service::call::{Call, CallResult, notify_error};
use infinity_social::facwar::membership;
use infinity_core::{messages::faction_warfare as text, time::filetime_now};
use marshal::Value;
pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "fwCharacterEnlistmentMgr" || !matches!(call.method, "GetMyEnlistment" | "GetMyDirectEnlistmentCooldownTimestamp" | "CreateMyDirectEnlistment" | "RemoveMyDirectEnlistment") { return None; }
    Some(async {
        let character = c.session.int("charid").filter(|id| *id > 0).ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
        let join = call.method == "CreateMyDirectEnlistment";
        if call.args.len() != usize::from(join) || (!matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(fields) if fields.is_empty())) { return Err(notify_error(text::INVALID_REQUEST)); }
        if matches!(call.method, "GetMyEnlistment" | "GetMyDirectEnlistmentCooldownTimestamp") {
            let state = membership::resolve_in(&c.db, character).await?;
            return Ok(if call.method == "GetMyEnlistment" { Value::tuple([state.faction_id, state.direct_faction_id, state.corp_faction_id].map(|v| v.map(Value::Int).unwrap_or(Value::None))) } else { Value::Int(if state.cooldown_until > filetime_now() { state.cooldown_until } else { 0 }) });
        }
        let faction = if join { Some(call.args[0].as_int().ok_or_else(|| notify_error(text::INVALID_FACTION))?) } else { None };
        let now = filetime_now();
        let sde = c.sde.clone();
        let _law = super::super::crimewatch::law::fence(&c.world).write_owned().await;
        c.db.transaction(|tx, outbox: &mut Outbox| {
            let sde = sde.clone();
            Box::pin(async move {
                if let Some(faction) = faction { membership::direct_join_in(tx, outbox, &sde, character, faction, now).await }
                else { membership::direct_leave_in(tx, outbox, character, now).await }
            })
        }, |state, outbox| std::future::ready({
            crate::scheduler::wake();
            dispatch_world(state, outbox, &c.world)
        })).await.map(|_| Value::None)
    }.await)
}
