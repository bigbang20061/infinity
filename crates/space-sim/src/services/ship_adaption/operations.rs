//! Atomic admitted chip, node and mission mutations on the canonical ledgers.
//! Lua runs before this transaction; character/subject guards and shared item
//! quantity writes roll back together. Notifications and Fit publication follow commit.

use std::{collections::BTreeMap, sync::Arc};
use infinity_core::{consts::{FLAG_HANGAR, IX_STACK_SIZE}};
use {infinity_storage::dao::{characters, items::{loading::ItemQuery, quantities::{self, QuantityChange}}, ship_adaption}, crate::{db::{Db, outbox::Outbox}, lua::content::{adaption::{self, Definitions}, protocol::{self, Identity as WireIdentity, Response}}, space::{NotifyTx, World}}}; use infinity_social::standings; use infinity_service::facts::{FactContext, FactOrigin, LoyaltyReason}; use infinity_service::call::{CallError, db_err, notify_error}; use infinity_service::identity::Identity;
use infinity_sde::Sde;
use marshal::Value;
use super::{policy::{self, Action, AdmittedPlan}, wire};
use crate::services::effects::online::{self, OnlineChanged};

pub(crate) fn refusal(definitions: &Definitions, key: &str) -> CallError {
    match definitions.message(key) {
        Some(text) => notify_error(text),
        None => db_err(anyhow::anyhow!("missing adaptation refusal text {key}")),
    }
}

pub(super) fn exchange_mutation(location: &characters::ship::Location, now: i64) -> standings::LoyaltyMutation {
    standings::LoyaltyMutation {
        reason: LoyaltyReason::ChipExchange, occurred_at: now,
        context: FactContext { corporation_id: Some(location.corporation), alliance_id: location.alliance, faction_id: None, ship_id: location.ship, ship_type_id: None, system_id: location.system, station_id: location.station, origin: FactOrigin::Natural },
    }
}

pub(crate) async fn commit(db: &Db, world: &World, sender: &NotifyTx, sde: Arc<Sde>, identity: Identity, user: i64, expected: i64, plan: Arc<AdmittedPlan>, item_id: Option<i64>) -> Result<(), CallError> {
    let now = infinity_core::time::filetime_now();
    let fences = online::capture_online_fences(world, &[identity.char_id]).await;
    db.transaction(
        |tx, outbox: &mut Outbox<OnlineChanged>| {
            let plan = plan.clone();
            let sde = sde.clone();
            let fences = fences.clone();
            Box::pin(async move {
                let policy = plan.policy();
                let definitions = policy.adaption().ok_or_else(|| db_err(anyhow::anyhow!("admitted policy is not adaptation")))?;
                let version = policy.version();
                let character = identity.char_id;
                characters::selection::lock_character(tx, character).await.map_err(db_err)?;
                let location = characters::ship::current(tx, character).await.map_err(db_err)?
                    .ok_or_else(|| refusal(definitions, adaption::INVALID))?;
                if !characters::selection::owns(tx, character, user).await.map_err(db_err)? {
                    return Err(refusal(definitions, adaption::INVALID));
                }
                if let Action::Node(super::policy::NodeAction::Finish { online_qa, .. }) = plan.action() {
                    if !online_qa || infinity_storage::dao::accounts::authentication::role(tx, user).await.map_err(db_err)?.is_none_or(|role| role & infinity_core::consts::ROLE_QA == 0) {
                        return Err(refusal(definitions, adaption::INVALID));
                    }
                }
                let subject = ship_adaption::lock_subject(tx, character, version).await.map_err(db_err)?;
                if subject.revision != expected { return Err(refusal(definitions, adaption::CONFLICT)); }
                match plan.action() {
                    Action::Node(action) => {
                        super::nodes::apply(tx, outbox, &sde, definitions, version, identity, user, expected, action, &location, &fences, now).await?;
                    }
                    Action::Inject { type_id, quantity, credit_type, credit_quantity } => {
                        let item_id = item_id.ok_or_else(|| refusal(definitions, adaption::ITEM))?;
                        let station = location.station.filter(|station| sde.map.station(*station).is_some())
                            .filter(|station| identity.station_id == Some(*station))
                            .ok_or_else(|| refusal(definitions, adaption::ITEM))?;
                        if !infinity_storage::dao::items::reservations::reserved(tx, &[item_id]).await.map_err(db_err)?.is_empty() { return Err(refusal(definitions, adaption::ITEM)); }
                        let item = infinity_service::items::load_items(tx, &sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.pop()
                            .ok_or_else(|| refusal(definitions, adaption::ITEM))?;
                        let amount = i64::from(*quantity);
                        if item.owner_id != character || item.location_id != station || item.flag_id != FLAG_HANGAR || item.singleton
                            || item.type_id != *type_id || item.quantity < amount || amount <= 0
                            || policy::conversion(&sde, definitions, item.type_id, *quantity) != Some((*credit_type, *credit_quantity)) { return Err(refusal(definitions, adaption::ITEM)); }
                        let remaining = item.quantity - amount;
                        let changes = BTreeMap::from([(item_id, QuantityChange::new(&item, (remaining > 0).then_some(remaining)))]);
                        if !quantities::apply(tx, &changes).await.map_err(db_err)? { return Err(refusal(definitions, adaption::CONFLICT)); }
                        if !ship_adaption::chips::credit(tx, character, *credit_type, *credit_quantity).await.map_err(db_err)? { return Err(refusal(definitions, adaption::OVERFLOW)); }
                        if !ship_adaption::advance(tx, character, expected, version).await.map_err(db_err)? { return Err(refusal(definitions, adaption::CONFLICT)); }
                        let snapshot = ship_adaption::snapshot(tx, character).await.map_err(db_err)?;
                        if remaining == 0 { infinity_service::items::notify_item_removed(outbox, item); }
                        else { infinity_service::items::notify_item_change(tx, &sde, outbox, item_id, vec![(IX_STACK_SIZE, Value::Int(i64::from(item.quantity)))]).await?; }
                        wire::notice(outbox, "OnUserResponsed", wire::user(definitions, &snapshot, user, character)?);
                    }
                    Action::Exchange { issuer, chips, total } => {
                        for &(type_id, quantity) in chips.iter() {
                            if !ship_adaption::chips::debit(tx, character, type_id, quantity).await.map_err(db_err)? { return Err(refusal(definitions, adaption::CHIPS)); }
                        }
                        standings::add_lp(tx, outbox, character, *issuer, *total, exchange_mutation(&location, now)).await?;
                        if !ship_adaption::advance(tx, character, expected, version).await.map_err(db_err)? { return Err(refusal(definitions, adaption::CONFLICT)); }
                        let snapshot = ship_adaption::snapshot(tx, character).await.map_err(db_err)?;
                        wire::notice(outbox, "OnUserResponsed", wire::user(definitions, &snapshot, user, character)?);
                        let text = protocol::encode_content_text(Response::Exchange { identity: WireIdentity { user, character }, corporation: *issuer }).map_err(db_err)?;
                        wire::notice(outbox, "OnChipExchangeSuccessed", text);
                    }
                }
                Ok(())
            })
        },
        |value, outbox| async move {
            online::dispatch_mixed_entries(value, outbox, world, Ok, |_| unreachable!("only online changes"),
                |notification| online::dispatch_notification(notification, world, sender, Some(identity.char_id)))
        },
    ).await
}
