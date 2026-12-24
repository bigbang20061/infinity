//! Guarded deployment debit and trace-authorized transfer transaction adapter.
//! Mirrors randomJumpMgr's item consumption and OnItemChange. game.items uses
//! the shared quantity plan and inventory notifications. Stage two returns the
//! anchor's full cargo after the group checkpoint and extends persistent PvP
//! floors only for explicit filament dogma; it never charges another filament.
use std::collections::BTreeMap;
use infinity_core::{consts::{FLAG_CARGO, IX_STACK_SIZE}, time::filetime_now};
use infinity_service::{call::db_err, items::{load_items, notify_owner_item_change, notify_owner_item_removed}};
use infinity_storage::{Executor, dao::items::{loading::{Item, ItemQuery}, quantities::{self, QuantityChange}}};
use crate::db::outbox::Outbox;
use super::*;

pub(super) async fn read(c: &Client, item_id: i64, anchor: &OnlineSession) -> Result<(Item, Attributes, i32), CallError> {
    let character = anchor.character_id;
    let item = load_items(&c.db, &c.sde, ItemQuery::Id(item_id)).await.map_err(db_err)?.pop()
        .ok_or_else(|| failure(Code::KeyNotFound, []))?;
    let ty = c.sde.types.get(item.type_id).ok_or_else(|| failure(Code::InvalidKeyType, [character]))?;
    let family = KEY_GROUPS.iter().position(|group| ty.group_id == Some(*group))
        .ok_or_else(|| failure(Code::InvalidKeyType, [character]))?;
    let attributes = Attributes::read(ty).map_err(CallError::Internal)?;
    if attributes.expired(filetime_now()) {
        return Err(error::expired(item.type_id, attributes.last_jump.ok_or_else(unavailable)?));
    }
    if item.owner_id != character { return Err(failure(Code::InvalidOwner, [character])); }
    if Some(item.location_id) != anchor.ship_id || item.flag_id != FLAG_CARGO {
        return Err(failure(Code::ItemNotReachable, [i64::from(item.type_id)]));
    }
    if item.quantity < 1 { return Err(failure(Code::InvalidKeyAmount, [])); }
    Ok((item, attributes, TRACE_TYPES[family]))
}

pub(super) async fn debit_in(ex: &(impl Executor + ?Sized), outbox: &mut Outbox, item: &Item, attributes: &Attributes) -> Result<(), CallError> {
    if attributes.expired(filetime_now()) {
        return Err(error::expired(item.type_id, attributes.last_jump.ok_or_else(unavailable)?));
    }
    if !infinity_storage::dao::items::reservations::reserved(ex, &[item.item_id]).await.map_err(db_err)?.is_empty() {
        return Err(failure(Code::ItemNotReachable, [i64::from(item.type_id)]));
    }
    let left = (item.quantity > 1).then_some(item.quantity - 1);
    if !quantities::apply(ex, &BTreeMap::from([(item.item_id, QuantityChange::new(item, left))])).await.map_err(db_err)? {
        return Err(failure(Code::InvalidKeyAmount, []));
    }
    if let Some(quantity) = left {
        let remaining = Item { quantity, ..item.clone() };
        notify_owner_item_change(outbox, &remaining, item.owner_id, vec![(IX_STACK_SIZE, Value::Int(item.quantity))]);
    } else { notify_owner_item_removed(outbox, item.clone(), item.owner_id); }
    Ok(())
}

impl Cost {
    pub(crate) async fn spend_in(&self, tx: &(impl Executor + ?Sized), outbox: &mut Outbox,
        sde: &infinity_sde::Sde, anchor: i64, ship: i64) -> Result<(Vec<Item>, Vec<(i64, i64)>), CallError> {
        let record = &self.reservation.record;
        if !self.reservation.valid() || record.owner != anchor
            || record.members[0].expected.ship_id != Some(ship) || filetime_now() >= record.expires {
            return Err(unavailable());
        }
        admission::cargo_in(tx, sde, &record.members, &self.capacities).await?;
        let deadlines = if let Some(seconds) = record.attributes.pvp_seconds {
            let characters: Vec<_> = record.members.iter().map(|member| member.expected.character_id).collect();
            crate::services::crimewatch::pvp::pvp_extend_in(tx, outbox, &characters, seconds).await?
        } else { Vec::new() };
        let cargo = load_items(tx, sde, ItemQuery::LocationFlags(ship, &infinity_service::inventory::CYCLE_CARGO_FLAGS)).await.map_err(db_err)?;
        Ok((cargo, deadlines))
    }

    pub(crate) async fn after_commit(&self, world: &Arc<World>, source: i64, _dest: i64, _anchor: i64,
        deadlines: Vec<(i64, i64)>) {
        self.reservation.consume();
        let id = self.reservation.record.id;
        world.with(source, move |s| { s.remove_ball(id); }).await;
        crate::services::crimewatch::pvp::pvp_publish(world, &deadlines);
    }
}
