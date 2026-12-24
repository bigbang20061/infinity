//! Owner and location lookup for `lookupSvc`, used by corporation invitations,
//! `searchOld.py`, the wallet recipient picker, `pcownerpickerdialog.py` and `war_cso.py`.
//! Searches active game owners and startup SDE names; structures and aggressive
//! war permits are not supported. Location lookup never queries the database.

use infinity_core::{consts::{TYPE_ALLIANCE, TYPE_CHARACTER, TYPE_CORPORATION, TYPE_FACTION}, messages};
use infinity_storage::{dao, Executor};
use infinity_sde::Sde;
use infinity_service::call::{Call, CallResult, db_err, notify_error}; use infinity_service::values::keyval;
use marshal::Value;
use std::collections::HashSet;

pub async fn dispatch(db: &(impl Executor + ?Sized), sde: &Sde, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "lookupSvc" { return None; }
    if matches!(call.method, "LookupNoneNPCAccountOwners" | "LookupKnownLocationsByGroup")
        && !matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(entries) if entries.is_empty()) {
        return Some(Err(notify_error(messages::lookup::INVALID)));
    }
    match call.method {
        "LookupWarableCorporationsOrAlliances" => Some(war_lookup(db, call).await),
        "LookupEvePlayerCharacters" | "LookupOwners" | "LookupPCOwners" | "LookupNoneNPCAccountOwners" => Some(owner_lookup(db, sde, call).await),
        "LookupKnownLocationsByGroup" => Some(location_lookup(sde, call)),
        _ => None,
    }
}

async fn war_lookup(db: &(impl Executor + ?Sized), call: &Call<'_>) -> CallResult {
    if call.args.len() != 2 { return Err(notify_error(messages::wars::INVALID)); }
    let text = call.args.first().and_then(Value::as_text).ok_or_else(|| notify_error(messages::wars::INVALID))?;
    let exact = match call.args.get(1) {
        Some(Value::Bool(value)) => *value,
        _ => return Err(notify_error(messages::wars::INVALID)),
    };
    let text = text.trim();
    if text.is_empty() { return Err(notify_error(messages::wars::INVALID)); }
    let corps = dao::corporations::wars::search(db, text, exact).await.map_err(db_err)?;
    let alliances = dao::alliances::wars::search(db, text, exact).await.map_err(db_err)?;
    let row = |id, name: String, type_id| keyval(vec![
        ("ownerID", Value::Int(id)), ("name", Value::unicode(name)),
        ("typeID", Value::Int(type_id)), ("warPermit", Value::Bool(false)),
    ]);
    Ok(Value::list(corps.into_iter().map(|r| row(r.id, r.name, TYPE_CORPORATION))
        .chain(alliances.into_iter().map(|r| row(r.id, r.name, TYPE_ALLIANCE)))))
}

async fn owner_lookup(db: &(impl Executor + ?Sized), sde: &Sde, call: &Call<'_>) -> CallResult {
    if call.args.len() != 2 { return Err(notify_error(messages::lookup::INVALID)); }
    let text = call.args[0].as_text().ok_or_else(|| notify_error(messages::lookup::INVALID))?;
    let text = text.trim();
    let exact = match &call.args[1] {
        Value::Bool(value) => *value,
        Value::Int(value) => *value != 0,
        Value::BigLong(value) => value.iter().any(|byte| *byte != 0),
        _ => return Err(notify_error(messages::lookup::INVALID)),
    };
    if text.is_empty() { return Ok(Value::list([])); }
    let characters = dao::characters::lookup::search(db, text, exact).await.map_err(db_err)?;
    if call.method == "LookupEvePlayerCharacters" {
        return Ok(Value::list(characters.into_iter().map(|r| keyval(vec![("characterID", Value::Int(r.id))]))));
    }
    let mut owners: Vec<(i64, String, i64)> = characters.into_iter().map(|r| (r.id, r.name, i64::from(TYPE_CHARACTER))).collect();
    owners.extend(dao::corporations::wars::search(db, text, exact).await.map_err(db_err)?.into_iter().map(|r| (r.id, r.name, TYPE_CORPORATION)));
    if call.method != "LookupNoneNPCAccountOwners" {
        owners.extend(dao::alliances::wars::search(db, text, exact).await.map_err(db_err)?.into_iter().map(|r| (r.id, r.name, TYPE_ALLIANCE)));
    } else {
        owners.retain(|(id, _, _)| sde.characters.npc_character(*id).is_none() && sde.npc_corporations.get(*id).is_none());
    }
    if call.method == "LookupOwners" {
        let needle = text.to_lowercase();
        let matches = |name: &str| { let name = name.to_lowercase(); if exact { name == needle } else { name.contains(&needle) } };
        for r in sde.characters.npc_characters() {
            let name = r.name_id.and_then(|id| sde.localization.chinese(id)).or(r.name.as_deref());
            if let Some(name) = name.filter(|name| matches(name)) { owners.push((r.character_id, name.to_owned(), i64::from(TYPE_CHARACTER))); }
        }
        for r in sde.npc_corporations.iter() {
            if let Some(name) = r.name.as_deref().filter(|name| matches(name)) { owners.push((r.corporation_id, name.to_owned(), TYPE_CORPORATION)); }
        }
        for r in sde.factions.iter() {
            if let Some(name) = r.name.as_deref().filter(|name| matches(name)) { owners.push((r.faction_id, name.to_owned(), TYPE_FACTION)); }
        }
    }
    owners.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)).then(a.2.cmp(&b.2)));
    let mut seen = HashSet::new();
    Ok(Value::list(owners.into_iter().filter(|(id, _, _)| seen.insert(*id)).filter_map(|(id, name, type_id)| {
        let group = sde.types.get(i32::try_from(type_id).ok()?)?.group_id?;
        Some(keyval(vec![("ownerID", Value::Int(id)), ("ownerName", Value::unicode(name)), ("typeID", Value::Int(type_id)), ("groupID", Value::Int(i64::from(group)))]))
    })))
}


/// `appConst.groupRegion` and `appConst.groupConstellation`, also their inventory type IDs.
const GROUP_REGION: i64 = 3;
const GROUP_CONSTELLATION: i64 = 4;

fn location_lookup(sde: &Sde, call: &Call<'_>) -> CallResult {
    let [Value::Int(group), text] = call.args else { return Err(notify_error(messages::lookup::INVALID)); };
    let text = text.as_text().ok_or_else(|| notify_error(messages::lookup::INVALID))?;
    let text = text.trim();
    if text.is_empty() { return Ok(Value::list([])); }
    let needle = infinity_sde::localization::normalize_search_name(text);
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for (id, name) in sde.map.names().filter(|(_, name)| name.contains(&needle)) {
        let type_id = match *group {
            GROUP_REGION if sde.map.region(id).is_some() => GROUP_REGION,
            GROUP_CONSTELLATION if sde.map.constellation(id).is_some() => GROUP_CONSTELLATION,
            infinity_core::consts::GROUP_SOLAR_SYSTEM if sde.map.system(id).is_some() => i64::from(infinity_core::consts::TYPE_SOLAR_SYSTEM),
            infinity_core::consts::GROUP_STATION => {
                let Some(type_id) = sde.map.station(id).and_then(|station| station.type_id) else { continue };
                type_id
            }
            _ => {
                let Some(celestial) = sde.map.celestial(id).filter(|celestial| celestial.group_id == Some(*group)) else { continue };
                let Some(type_id) = celestial.type_id else { continue };
                type_id
            }
        };
        if seen.insert(id) { rows.push((id, name, type_id)); }
    }
    rows.sort_unstable_by_key(|row| row.0);
    Ok(Value::list(rows.into_iter().map(|(id, name, type_id)| keyval([
        ("itemID", Value::Int(id)), ("itemName", Value::unicode(name)),
        ("typeID", Value::Int(type_id)), ("groupID", Value::Int(*group)),
    ]))))
}
