//! Current-system ESS bank reads, links, key unlocks and theft history.
//! Mirrors dynamicResourceSvc.py and transaction_history_window_controller.py.
//! Durable bank authority uses game.ess_*; online links and simulation deadlines
//! use the system actor, and writes acknowledge success with Python None.
use crate::client::Client;
use infinity_service::call::{Call, CallResult};
use infinity_storage::dao::ess::{history, systems};
use marshal::Value;
use super::wire;

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "essMgr" || !matches!(call.method,
        "GetDataForClientSolarSystem" | "GetMainBankTheftsForClientSolarSystem" |
        "GetReserveBankTheftsForClientSolarSystem" | "IsClientLinkedToReserveBank" |
        "AttemptLinkToMainBank" | "AttemptLinkToReserveBank" | "RequestMainBankUnlink" |
        "RequestReserveBankUnlink" | "RequestUnlockReserveBank") { return None; }
    Some(query(c, call).await)
}

async fn query(c: &Client, call: &Call<'_>) -> CallResult {
    let unlock = call.method == "RequestUnlockReserveBank";
    let identity = wire::boundary(c, call, usize::from(unlock))?;
    use crate::space::ess::Bank;
    match call.method {
        "AttemptLinkToMainBank" => { super::bank_links::link(c, &identity, Bank::Main).await?; return Ok(Value::None); }
        "AttemptLinkToReserveBank" => { super::bank_links::link(c, &identity, Bank::Reserve).await?; return Ok(Value::None); }
        "RequestMainBankUnlink" => { super::bank_links::unlink(c, &identity, Bank::Main).await?; return Ok(Value::None); }
        "RequestReserveBankUnlink" => { super::bank_links::unlink(c, &identity, Bank::Reserve).await?; return Ok(Value::None); }
        "RequestUnlockReserveBank" => {
            let key = infinity_service::call::value_positive_id(call.args.first()).ok_or_else(||
                infinity_service::call::notify_error(infinity_core::messages::ess::INVALID_REQUEST))?;
            super::reserve::unlock(c, &identity, key).await?;
            return Ok(Value::None);
        }
        "IsClientLinkedToReserveBank" => {
            let character = identity.char_id;
            let linked = if let Some(system) = identity.system_id {
                c.world.with(system, move |s| s.ess_links(Bank::Reserve).iter().any(|link| link.character == character)).await.unwrap_or(false)
            } else { false };
            return Ok(Value::Bool(linked));
        }
        _ => {}
    }
    let system = identity.system_id.filter(|id| c.sde.ess.systems().binary_search(id).is_ok());
    if call.method == "GetDataForClientSolarSystem" {
        let Some(system) = system else { return Ok(Value::None); };
        c.world.system(system).await.map_err(infinity_service::call::db_err)?;
        let row = systems::read(&c.db, system).await?
            .ok_or_else(|| anyhow::anyhow!("eligible ESS system was not initialized"))?;
        let links = c.world.with(system, |s| {
            let mut links = s.ess_links(Bank::Main);
            links.extend(s.ess_links(Bank::Reserve));
            links
        }).await.ok_or_else(super::authority::refused)?;
        return Ok(wire::data(&row, &links));
    }
    let Some(system) = system else { return Ok(Value::list([])); };
    let reserve = call.method == "GetReserveBankTheftsForClientSolarSystem";
    let thefts = history::thefts(&c.db, system, reserve).await?;
    Ok(Value::list(thefts.into_iter().map(|theft| {
        let mut fields = vec![
            (Value::str("characterID"), Value::Int(theft.character_id)),
            (Value::str("amount"), Value::Float(theft.amount.wire_isk())),
        ];
        if reserve { fields.push((Value::str("lastTheft"), Value::Int(theft.last_theft))); }
        Value::Dict(fields)
    })))
}
