//! corp_ui_home and corpStructureSettingsCont defaults for future transfers/deployments.
//! Current admission and effective roles protect game.corporation_structure_defaults.
use infinity_core::{consts::{ROLE_DIRECTOR, ROLE_STATION_MANAGER}, messages};
use infinity_service::{call::{Call, CallError, CallResult, notify_error}, corporation};
use infinity_storage::{dao::{corporations::registry, structures::profiles::defaults}, transaction::TransactionContext};
use marshal::Value;

#[derive(Clone, Copy)]
enum Request { ReadHour, SetHour(i64), ReadAccept, SetAccept(bool) }

fn hour(value: i64) -> Value { Value::Tuple(vec![Value::Int(255), Value::Int(value)]) }

pub(super) async fn execute<C: TransactionContext<()>>(db: &C, actor: i64, corp: i64, call: &Call<'_>) -> CallResult {
    let request = match (call.method, call.args) {
        ("GetStructureReinforceDefault", []) => Request::ReadHour,
        ("SetStructureReinforceDefault", [Value::Int(h)]) if (0..=23).contains(h) => Request::SetHour(*h),
        ("DoesMyCorpAcceptStructures", []) => Request::ReadAccept,
        ("RegisterNewAcceptStructureSettings", [Value::Bool(b)]) => Request::SetAccept(*b),
        _ => return Err(notify_error(messages::structures::INVALID_SETTING)),
    };
    db.transaction(|tx, _: &mut ()| Box::pin(async move {
        let denied = || notify_error(messages::INSUFFICIENT_ROLE_FOR_OPERATION);
        let player = corporation::is_player_corp(corp);
        if player && !registry::lock_admission(tx, &[], &[corp], &[actor]).await? { return Err(denied()); }
        let auth = corporation::load(tx, actor).await?.filter(|a| a.corporation == corp && corp > 0).ok_or_else(denied)?;
        if !player {
            return match request {
                Request::ReadHour => Ok(hour(defaults::Defaults::default().reinforce_hour)),
                Request::ReadAccept => Ok(Value::Bool(false)),
                _ => Err(denied()),
            };
        }
        let manager = corporation::allows(&auth, corp, ROLE_STATION_MANAGER);
        match request {
            Request::ReadHour if manager => Ok(hour(defaults::get(tx, corp).await?.reinforce_hour)),
            Request::ReadAccept if auth.live => Ok(Value::Bool(defaults::get(tx, corp).await?.accept_structures)),
            Request::SetHour(h) if manager => { defaults::set_hour(tx, corp, h).await?; Ok(Value::None) }
            Request::SetAccept(b) if corporation::allows(&auth, corp, ROLE_DIRECTOR) => {
                defaults::set_accept(tx, corp, b).await?;
                Ok(Value::None)
            }
            _ => Err(denied()),
        }
    }), |value, ()| std::future::ready(Ok::<_, CallError>(value))).await
}
