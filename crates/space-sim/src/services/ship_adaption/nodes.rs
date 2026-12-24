//! Node purchase and mission lifecycle inside the existing admitted adaptation transaction.
//! Mirrors adaptTreeSvc.py unlock/assignment and quest-progress QA actions. Static rules
//! come from the pinned package; item quantities and task history remain canonical DAOs.

use std::{collections::BTreeMap, sync::Arc};
use infinity_core::consts::{FLAG_HANGAR, IX_STACK_SIZE};
use infinity_storage::{Executor, dao::{self, ship_adaption}};
use infinity_service::call::{CallError, db_err};
use marshal::Value;
use crate::{db::outbox::Outbox, lua::content::{adaption::{self, Definitions, raw::Unlock}, protocol::{self, Response, Identity}}, services::effects::online::{self, OnlineChanged, OnlineFences}};
use super::{operations::refusal, policy::NodeAction, wire};

pub(super) async fn apply(
    tx: &(impl Executor + ?Sized), outbox: &mut Outbox<OnlineChanged>, sde: &Arc<infinity_sde::Sde>,
    definitions: &Definitions, version: &str, identity: infinity_service::identity::Identity,
    user: i64, expected: i64, action: &NodeAction, location: &dao::characters::ship::Location,
    fences: &OnlineFences, at: i64,
) -> Result<(), CallError> {
    let character = identity.char_id;
    let node = action.node();
    let purchase = definitions.purchase(node).ok_or_else(|| refusal(definitions, adaption::INVALID))?;
    let snapshot = ship_adaption::full_snapshot(tx, character).await.map_err(db_err)?;
    let level = snapshot.nodes.iter().find(|row| row.node_id == i64::from(node)).map_or(0, |row| row.level);
    if purchase.prerequisite.is_some_and(|parent| !snapshot.nodes.iter().any(|row| row.node_id == i64::from(parent) && row.level > 0)) {
        return Err(refusal(definitions, adaption::INVALID));
    }
    if level >= i64::from(purchase.max_level) { return Err(refusal(definitions, adaption::INVALID)); }
    if matches!(action, NodeAction::Finish { .. }) {
        let maximum = mission_max(definitions, node)?;
        if snapshot.missions.iter().any(|row| row.node_id == i64::from(node) && !row.completed && row.progress >= maximum) { return Ok(()); }
    }
    if !ship_adaption::advance(tx, character, expected, version).await.map_err(db_err)? { return Err(refusal(definitions, adaption::CONFLICT)); }
    let mut consumed = Vec::new();
    let mut source_changed = false;
    match action {
        NodeAction::Unlock { level: planned, offered, .. } => {
            if i64::from(*planned) != level { return Err(refusal(definitions, adaption::CONFLICT)); }
            match purchase.unlock {
                Unlock::Material => {
                    let station = docked(definitions, sde, identity, location)?;
                    let recipe = purchase.costs.get(usize::try_from(level).map_err(db_err)?).ok_or_else(|| refusal(definitions, adaption::INVALID))?;
                    let mut totals = BTreeMap::<i32, u32>::new();
                    for item in offered.iter() {
                        if !recipe.items.contains_key(&item.type_id) { return Err(refusal(definitions, adaption::ITEM)); }
                        if item.quantity == 0 && recipe.items.get(&item.type_id) != Some(&0) { return Err(refusal(definitions, adaption::ITEM)); }
                        let total = totals.entry(item.type_id).or_default();
                        *total = total.checked_add(item.quantity).ok_or_else(|| refusal(definitions, adaption::OVERFLOW))?;
                    }
                    totals.retain(|_, quantity| *quantity > 0);
                    if !totals.iter().eq(recipe.items.iter().filter(|(_, quantity)| **quantity > 0)) { return Err(refusal(definitions, adaption::ITEM)); }
                    let ids: Vec<_> = offered.iter().map(|row| row.item).collect();
                    if !dao::items::reservations::reserved(tx, &ids).await.map_err(db_err)?.is_empty() { return Err(refusal(definitions, adaption::ITEM)); }
                    let items = infinity_service::items::load_items(tx, sde, dao::items::loading::ItemQuery::Ids(&ids)).await.map_err(db_err)?;
                    if items.len() != offered.len() { return Err(refusal(definitions, adaption::ITEM)); }
                    let mut changes = BTreeMap::new();
                    let mut originals = Vec::with_capacity(offered.len());
                    for (offered, item) in offered.iter().zip(items) {
                        let amount = i64::from(offered.quantity);
                        if item.item_id != offered.item || item.owner_id != character || item.location_id != station || item.flag_id != FLAG_HANGAR || item.singleton || item.type_id != offered.type_id || item.quantity < amount { return Err(refusal(definitions, adaption::ITEM)); }
                        if amount == 0 { continue; }
                        let remaining = item.quantity - amount;
                        changes.insert(item.item_id, dao::items::quantities::QuantityChange::new(&item, (remaining > 0).then_some(remaining)));
                        originals.push((item, remaining));
                    }
                    if !dao::items::quantities::apply(tx, &changes).await.map_err(db_err)? { return Err(refusal(definitions, adaption::CONFLICT)); }
                    for (&type_id, &quantity) in &recipe.chips {
                        if quantity == 0 { continue; }
                        if !ship_adaption::chips::debit(tx, character, type_id, quantity).await.map_err(db_err)? { return Err(refusal(definitions, adaption::CHIPS)); }
                        consumed.push(protocol::ConsumedChip { type_id, consumed_quantity: quantity, last_quantity: 0 });
                    }
                    for (item, remaining) in originals {
                        if remaining == 0 { infinity_service::items::notify_item_removed(outbox, item); }
                        else { infinity_service::items::notify_item_change(tx, sde, outbox, item.item_id, vec![(IX_STACK_SIZE, Value::Int(item.quantity))]).await?; }
                    }
                }
                Unlock::Mission => {
                    if !offered.is_empty() { return Err(refusal(definitions, adaption::ITEM)); }
                    let required = mission_max(definitions, node)?;
                    if !ship_adaption::missions::complete(tx, character, i64::from(node), required, at).await.map_err(db_err)? { return Err(refusal(definitions, adaption::INVALID)); }
                }
                Unlock::NotUsed => return Err(refusal(definitions, adaption::INVALID)),
            }
            if !ship_adaption::nodes::upgrade(tx, character, i64::from(node), level, at).await.map_err(db_err)? { return Err(refusal(definitions, adaption::CONFLICT)); }
            source_changed = true;
        }
        NodeAction::Assign { .. } => {
            docked(definitions, sde, identity, location)?;
            if purchase.unlock != Unlock::Mission { return Err(refusal(definitions, adaption::INVALID)); }
            if ship_adaption::missions::assign(tx, character, i64::from(node), at).await.map_err(db_err)?.is_none() { return Err(refusal(definitions, adaption::INVALID)); }
        }
        NodeAction::Finish { .. } => {
            if purchase.unlock != Unlock::Mission { return Err(refusal(definitions, adaption::INVALID)); }
            let maximum = mission_max(definitions, node)?;
            let task = ship_adaption::missions::ensure_inactive(tx, character, i64::from(node), at).await.map_err(db_err)?;
            let carry = infinity_core::binary_amount::BinaryAmount { coefficient: "0".into(), exponent: 0 };
            if !ship_adaption::missions::save_progress(tx, character, &task, maximum, &carry, maximum, at).await.map_err(db_err)? { return Err(refusal(definitions, adaption::CONFLICT)); }
            wire::notice(outbox, "OnMissionProgressAdded", protocol::encode_content_text(Response::Progress { identity: Identity { user, character }, node, added: u32::try_from(maximum - task.progress).map_err(db_err)?, last_progress: u32::try_from(maximum).map_err(db_err)? }).map_err(db_err)?);
        }
    }
    let snapshot = ship_adaption::full_snapshot(tx, character).await.map_err(db_err)?;
    for chip in &mut consumed { chip.last_quantity = snapshot.ledger.chips.iter().find(|row| row.type_id == chip.type_id).map_or(0, |row| row.balance); }
    match action {
        NodeAction::Unlock { .. } => {
            wire::notice(outbox, "OnUserResponsed", wire::user(definitions, &snapshot.ledger, user, character)?);
            wire::notice(outbox, "OnTreeResponsed", wire::tree(definitions, &snapshot, user, character, wire::node_tree(definitions, node)?, Some(node), &consumed)?);
            if purchase.unlock == Unlock::Mission { wire::notice(outbox, "OnMissionResponsed", wire::missions(&snapshot, user, character)?); }
        }
        NodeAction::Assign { .. } => {
            wire::notice(outbox, "OnMissionResponsed", wire::missions(&snapshot, user, character)?);
            wire::notice(outbox, "OnActiveMissionChanged", protocol::encode_content_text(Response::Active { identity: Identity { user, character }, node }).map_err(db_err)?);
        }
        NodeAction::Finish { .. } => {
            wire::notice(outbox, "OnMissionResponsed", wire::missions(&snapshot, user, character)?);
            wire::notice(outbox, "OnTreeResponsed", wire::tree(definitions, &snapshot, user, character, wire::node_tree(definitions, node)?, Some(node), &[])?);
        }
    }
    if source_changed {
        let inputs = online::reconcile_owner(tx, sde, outbox, fences, character, at).await?;
        outbox.operation(OnlineChanged::Character { owner: character, fences: fences.clone(), inputs });
    }
    Ok(())
}

fn mission_max(definitions: &Definitions, node: u32) -> Result<i64, CallError> {
    definitions.node(node).and_then(|node| node.unlock_mission_condition.as_ref()).map(|mission| mission.max_progress).ok_or_else(|| refusal(definitions, adaption::INVALID))
}

fn docked(definitions: &Definitions, sde: &infinity_sde::Sde, identity: infinity_service::identity::Identity, location: &dao::characters::ship::Location) -> Result<i64, CallError> {
    location.station.filter(|station| identity.station_id == Some(*station) && sde.map.station(*station).is_some()).ok_or_else(|| refusal(definitions, adaption::ITEM))
}
