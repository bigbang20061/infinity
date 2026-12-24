//! Terminal accounting after the last fuel settlement. Only ordinary blocks
//! and secondary strontium are at risk. SDE has no tower wreck mapping;
//! survivors use the persistent cargo container path, never a synthetic wreck.
use super::*;
use crate::services::{combat::ATTR_HP, crimewatch::{LostItem, asset_report::Report},
    inventory::persistent_debris::{DropSource, create_drop}, ship::loss::drops::dropped_units};
use dao::items::quantities::{self, QuantityChange};
use infinity_core::consts::FLAG_HANGAR;
use std::collections::BTreeMap;

fn draw(item: &Item, block: i32, seed: u64, probability: f64) -> Option<LostItem> {
    match item.flag_id {
        0 if item.type_id == block => (),
        SECONDARY if item.type_id == reinforcement::STRONTIUM => (),
        _ => return None,
    }
    let dropped = dropped_units(seed, item.item_id as u64, item.quantity, probability);
    Some(LostItem { type_id: item.type_id, flag: item.flag_id, singleton: false,
        dropped, destroyed: item.quantity - dropped, contents: vec![] })
}

async fn preserve(ex: &(impl Executor + ?Sized), out: &mut Outbox, sde: &Sde, item: &Item,
    homes: &mut BTreeMap<i64, (i64, Vec<i64>)>) -> Result<(), CallError> {
    let owner = item.owner_id;
    let (station, recipients) = match homes.entry(owner) {
        std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::btree_map::Entry::Vacant(entry) => {
            let (home, pilots) = if corporation::is_player_corp(owner) {
                (dao::corporations::registry::headquarters(ex, owner).await?.and_then(|h| h.station_id),
                    audience(ex, owner).await?)
            } else {
                (dao::characters::ship::home_station(ex, owner).await?, vec![owner])
            };
            let station = home.filter(|id| sde.map.station(*id).is_some()).ok_or_else(invalid)?;
            entry.insert((station, pilots))
        }
    };
    require(store::return_stack(ex, item, *station, FLAG_HANGAR).await?)?;
    let returned = Item { location_id: *station, flag_id: FLAG_HANGAR, ..item.clone() };
    bays::notify(out, recipients, Some(item), Some(&returned));
    Ok(())
}

pub(super) async fn destroy(ex: &(impl Executor + ?Sized), out: &mut Outbox, sde: &Sde,
    r: &Tower, hit: TowerHit, seed: u64, now: i64) -> Result<Option<i64>, CallError> {
    let items = fuel::inventory(ex, sde, r).await?;
    let root = one(ex, sde, r.item_id).await?;
    require(root.type_id == r.type_id && root.location_id == r.system_id && root.owner_id == r.corp_id
        && root.singleton && root.quantity == 1)?;
    let spec = sde.starbases.deployable(r.type_id).ok_or_else(invalid)?;
    let block = spec.resources.iter().find(|v| v.purpose == 1 && v.faction_id.is_none())
        .ok_or_else(invalid)?.type_id;
    let probability = crate::lua::content_policy("ship_loss")?.ship_loss().ok_or_else(invalid)?.drop_probability();
    let mut homes = BTreeMap::new();
    let mut changes = BTreeMap::new();
    let mut lost = Vec::new();
    let mut survivors = Vec::new();
    let recipients = audience(ex, r.corp_id).await?;
    for item in &items {
        let roll = if fuel::usable(item, r) { draw(item, block, seed, probability) } else { None };
        if let Some(line) = roll {
            if line.dropped > 0 { survivors.push((i64::from(line.type_id), line.dropped)); }
            lost.push(line);
            changes.insert(item.item_id, QuantityChange::new(item, None));
            bays::notify(out, &recipients, Some(item), None);
        } else {
            preserve(ex, out, sde, item, &mut homes).await?;
        }
    }
    let ty = sde.types.get(r.type_id).ok_or_else(invalid)?;
    let damage = ATTR_HP.into_iter().enumerate().map(|(i, attr)| {
        (hit.before[i] - hit.after[i].max(0.0)).max(0.0) * ty.fit_attribute(attr).unwrap_or_default()
    }).sum();
    let report = Report::tower(r.corp_id, (hit.aggressor > 0).then_some(hit.aggressor), hit.ship, hit.weapon, damage);
    let kill = report.write_in(ex, out, sde, r.system_id, r.corp_id, r.item_id, r.type_id, &lost, now).await?;
    let debris = if survivors.is_empty() { None } else {
        let source = DropSource { item: r.item_id, corporation: r.corp_id, system: r.system_id, type_id: r.type_id };
        Some(create_drop(ex, sde, source, r.position, now, &survivors, false, Some(kill)).await?)
    };
    changes.insert(root.item_id, QuantityChange::new(&root, None));
    require(store::destroy(ex, r).await? && quantities::apply(ex, &changes).await?
        && store::empty(ex, r.item_id).await?)?;
    bays::notify(out, &recipients, Some(&root), None);
    Ok(debris)
}

#[cfg(all(test, feature = "tests-services"))]
pub(super) mod tests;
