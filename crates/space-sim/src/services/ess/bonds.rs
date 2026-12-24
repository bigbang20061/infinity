//! Encrypted ESS bond issuance for `dynamicresources/client/ess` bank thefts.
//! Uses resident SDE types and the shared item deposit/hold APIs over game.items.
//! Callers own bank accounting, transactions and post-commit delivery; no wallet
//! credit or special bond redemption is provided here.

use crate::{db::outbox::Outbox, services::{inventory::hold_storage::{self, HoldCapacity}, items}};
use infinity_core::{consts::{FLAG_CARGO, IX_FLAG, IX_LOCATION_ID, IX_STACK_SIZE, LOCATION_JUNKYARD, MAX_STACK_QUANTITY}, isk::IskAmount};
use infinity_sde::Sde;
use infinity_service::{call::{db_err, notify_error, CallError}, items::{item_change_dict, item_row}};
use infinity_storage::{dao::items::{parent_locks::LockedItems, transfers::{self, DepositCandidate}}, Executor};
use marshal::Value;

/// SDE encrypted bonds, ordered by face value: 10M, 1M, 100K and 10K ISK.
const BONDS: [(i32, i128); 4] = [(55932, 1_000_000_000), (55933, 100_000_000), (55930, 10_000_000), (55931, 1_000_000)];
/// SDE volume shared by all four encrypted bond types, in cubic metres.
const BOND_VOLUME: f64 = 0.01;

pub(super) struct Issued {
    pub amount: IskAmount,
    pub inventory_full: bool,
}

fn plan(budget: i128, mut slots: i64) -> ([i64; 4], i128) {
    let mut remaining = budget.max(0);
    let mut quantities = [0; 4];
    for (index, (_, value)) in BONDS.iter().enumerate() {
        let quantity = (remaining / value).min(i128::from(slots)) as i64;
        quantities[index] = quantity;
        remaining -= i128::from(quantity) * value;
        slots -= quantity;
    }
    (quantities, budget.max(0) - remaining)
}

/// The caller holds the world ship lock, quiesces cargo producers and flushes
/// pending quantities in this transaction before calling. Capture `cargo` from
/// the real loaded Fit with FLAG_CARGO before entering the transaction; never
/// substitute base hull capacity. Binding checks the hull/override once, then
/// occupancy includes current cargo and reserved reloads under that hull lock.
/// Calls for multiple recipients follow ascending ship-ID lock order.
pub(super) async fn issue_in(
    tx: &(impl Executor + ?Sized), outbox: &mut Outbox, sde: &Sde,
    character: i64, cargo: &HoldCapacity, budget: IskAmount,
) -> Result<Issued, CallError> {
    if cargo.flag() != FLAG_CARGO {
        return Err(notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    }
    let Some(bound) = hold_storage::bind_hull(tx, sde, character, cargo).await? else {
        return Err(notify_error(infinity_core::messages::ITEM_NOT_AT_ORIGINAL_LOCATION));
    };
    let room = hold_storage::bound_room(tx, sde, cargo, &bound).await?;
    // Validate the frozen denomination profile against resident static data;
    // converting a base-price quote once is not authoritative f64 arithmetic.
    // Equal volumes let one actual free-space calculation cover every type.
    for (type_id, face_value) in BONDS {
        let price = sde.types.get(type_id).and_then(|ty| ty.base_price)
            .ok_or_else(|| anyhow::anyhow!("missing encrypted bond base price"))?;
        if IskAmount::from_isk(price).map_err(anyhow::Error::from)?.cents() != face_value {
            return Err(anyhow::anyhow!("invalid encrypted bond face value").into());
        }
        if infinity_service::item_volume::item_volume(sde, type_id, false, 1, None)? != BOND_VOLUME {
            return Err(anyhow::anyhow!("invalid encrypted bond volume").into());
        }
    }
    let requested = (budget.cents().max(0) / BONDS[3].1).min(i128::from(i64::MAX)) as i64;
    let slots = match room.capacity {
        crate::services::inventory::holds::CapacityLimit::Finite(capacity)
            if capacity.is_finite() && capacity >= 0.0 && room.used.is_finite() && room.used >= capacity => 0,
        _ => room.units(sde, FLAG_CARGO, BONDS[0].0, false, requested)?,
    };
    let (quantities, cents) = plan(budget.cents(), slots);
    let locks = LockedItems::held_hull(tx, &bound.item);
    for ((type_id, _), quantity) in BONDS.into_iter().zip(quantities) {
        let mut remaining = quantity;
        while remaining > 0 {
            let quantity = remaining.min(MAX_STACK_QUANTITY);
            let stack = transfers::deposit_stack(tx, cargo.ship(), FLAG_CARGO, type_id,
                character, quantity, None, DepositCandidate::InStatement, Some(&locks)).await.map_err(db_err)?;
            let receipt = items::enrich_deposit(sde, stack, quantity)?;
            for row in receipt.rows() {
                let change = match row.old_quantity {
                    Some(old) => vec![(IX_STACK_SIZE, Value::Int(old))],
                    None => vec![(IX_LOCATION_ID, Value::Int(LOCATION_JUNKYARD)), (IX_FLAG, Value::Int(i64::from(FLAG_CARGO)))],
                };
                outbox.notify_pilot(character, "OnItemChange", vec![item_row(&row.item), item_change_dict(change), Value::None]);
            }
            remaining -= quantity;
        }
    }
    let amount = IskAmount::from_cents(cents).ok_or_else(|| anyhow::anyhow!("invalid bond face value"))?;
    Ok(Issued { amount, inventory_full: cents < budget.cents().max(0) / BONDS[3].1 * BONDS[3].1 })
}

#[cfg(all(test, feature = "tests-combat"))]
mod tests;
