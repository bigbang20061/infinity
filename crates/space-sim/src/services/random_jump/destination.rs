//! Source legality and destination selection for `randomJumpController.py` and
//! `randomJumpSvc.py`. Uses resident SDE map/location pools and one request-local
//! `game.map_events` history query for Signal filaments. Ordinary destinations
//! must have a proven K-space gate distance; disconnected systems are excluded.
//! Signal weights are `1 + K`: K counts committed ship, NPC and pod kill events
//! from the last hour (`history.value1 + history.value3`, without double-counting NPCs).
//! Trace ownership, expiry, payment, cohort admission and landing placement are
//! handled by the lifecycle and transfer modules, not by this chooser.

use std::collections::{HashMap, hash_map::Entry};

use anyhow::Context;
use infinity_core::{consts::{FILETIME_HOUR, WORMHOLE_SYSTEM_START, WORMHOLE_SYSTEM_END}, time::filetime_now};
use infinity_sde::{Sde, map::{Map, SolarSystem}, random_jump::{
    self as pools, BORDER, EXORDIUM, EXTRACTION, HOME, INTERNAL, KRAI_PERUN,
    KRAI_SVAROG, KRAI_VELES, MINOR_VICTORY,
}};
use infinity_service::call::{CallError, db_err};
use infinity_storage::dao::map_telemetry::{self, HistoryStat};

use crate::db::Db;
use super::{attributes::Attributes, error::{self, Argument, Code}};

/// Client map security classification rounds raw security to one decimal place.
const HIGHSEC_MIN_SECURITY: f64 = 0.45;

fn refused(code: Code) -> CallError {
    error::refusal(vec![error::entry(code, [])])
}

fn source<'a>(sde: &'a Sde, origin: i64, character: i64, attrs: &Attributes) -> Result<&'a SolarSystem, CallError> {
    let map = &sde.map;
    let system = map.system(origin).context("random-jump source system is missing")?;
    let region = system.region_id.context("random-jump source region is missing")?;
    map.region(region).context("random-jump source region record is missing")?;
    if crate::services::abyssal::access::reserved(sde, origin) {
        return Err(error::refusal(vec![error::entry(Code::InAbyssSystem, [Argument::Integer(character)])]));
    }
    let disabled = system.disabled.context("random-jump source enabled state is missing")?;
    if matches!(attrs.location_list, Some(MINOR_VICTORY | EXTRACTION)) {
        if !pools::is_pochven(map, origin) {
            return Err(refused(Code::TriglavianSpaceOnly));
        }
        return Ok(system);
    }
    if pools::is_pochven(map, origin) {
        return Err(refused(if attrs.highsec_only { Code::HighsecOnly } else { Code::TriglavianSpaceDisallowed }));
    }
    if (WORMHOLE_SYSTEM_START..=WORMHOLE_SYSTEM_END).contains(&origin) {
        return Err(error::refusal(vec![error::entry(Code::WormholeSpaceDisallowed, [Argument::Integer(character)])]));
    }
    let security = system.security.context("random-jump source security is missing")?;
    if !security.is_finite() {
        return Err(anyhow::anyhow!("random-jump source security is nonfinite").into());
    }
    if disabled || !(pools::is_normal_kspace(map, origin) || (attrs.highsec_only && pools::is_exordium(map, origin))) {
        return Err(refused(Code::InBannedSystem));
    }
    if attrs.highsec_only && security < HIGHSEC_MIN_SECURITY {
        return Err(refused(Code::HighsecOnly));
    }
    Ok(system)
}

/// Validate source policy and return a nonempty legal pool without drawing or
/// querying activity. Deployment uses this before consuming the filament.
pub(super) fn candidates(sde: &Sde, origin: i64, character: i64, attrs: &Attributes) -> Result<Vec<i64>, CallError> {
    let source = source(sde, origin, character, attrs)?;
    let map = &sde.map;
    let destinations = match attrs.location_list {
        Some(list @ (KRAI_PERUN | KRAI_SVAROG | KRAI_VELES | BORDER | INTERNAL | HOME | MINOR_VICTORY | EXORDIUM)) => {
            let pool = sde.random_jump.pool(list).context("random-jump destination pool is missing")?;
            let mut destinations = Vec::with_capacity(pool.len());
            for &id in pool {
                let legal = match list {
                    MINOR_VICTORY => pools::is_normal_kspace(map, id),
                    EXORDIUM => pools::is_exordium(map, id),
                    _ => pools::is_pochven(map, id),
                };
                if !legal {
                    return Err(anyhow::anyhow!("random-jump resident pool contains an illegal destination {id}").into());
                }
                if id != origin { destinations.push(id); }
            }
            destinations
        }
        Some(EXTRACTION) => {
            // Startup derives these inclusive-distance pools from live coordinates
            // at the former K-space neighbour centroid, not moved Pochven centers.
            attrs.distance_max_ly.context("extraction distance attribute is missing")?;
            let pool = sde.random_jump.extraction(origin).context("random-jump extraction source pool is missing")?;
            for &id in pool {
                if !pools::is_normal_kspace(map, id) {
                    return Err(anyhow::anyhow!("random-jump extraction pool contains an illegal destination {id}").into());
                }
            }
            pool.to_vec()
        }
        Some(list) => return Err(anyhow::anyhow!("unsupported random-jump destination list {list}").into()),
        None => {
            let minimum = attrs.minimal_jumps.context("Needlejack minimum gate distance is missing")?;
            if minimum < 0 {
                return Err(anyhow::anyhow!("Needlejack minimum gate distance is negative").into());
            }
            let distances = gate_distances(map, origin)?;
            map.systems().filter(|system| {
                let id = system.solar_system_id;
                pools::is_normal_kspace(map, id)
                    && system.security.is_some_and(|security| security <= 0.0)
                    && system.region_id != source.region_id
                    && distances.get(&id).is_some_and(|distance| *distance >= minimum)
            }).map(|system| system.solar_system_id).collect()
        }
    };
    if destinations.is_empty() {
        return Err(anyhow::anyhow!("random-jump legal destination pool is empty").into());
    }
    Ok(destinations)
}

// Market routing is private and traverses all space; filament policy instead
// restricts every hop to enabled ordinary K-space and excludes unreachable nodes.
fn gate_distances(map: &Map, origin: i64) -> anyhow::Result<HashMap<i64, i64>> {
    let mut distances = HashMap::from([(origin, 0)]);
    let mut queue = vec![origin];
    let mut head = 0;
    while head < queue.len() {
        let system = queue[head];
        head += 1;
        let distance = distances[&system];
        for &next in map.jumps(system) {
            let row = map.system(next).context("random-jump gate destination system is missing")?;
            row.disabled.context("random-jump gate destination enabled state is missing")?;
            if !pools::is_normal_kspace(map, next) { continue; }
            if let Entry::Vacant(entry) = distances.entry(next) {
                entry.insert(distance + 1);
                queue.push(next);
            }
        }
    }
    Ok(distances)
}

/// Draw at the owner's jump action, not on a timer or at trace deployment.
/// Noise and every location-list family remain uniform and need no database read.
pub(super) async fn choose(db: &Db, sde: &Sde, origin: i64, character: i64, attrs: &Attributes) -> Result<i64, CallError> {
    let destinations = candidates(sde, origin, character, attrs)?;
    if attrs.location_list.is_some() || !attrs.active_system {
        return Ok(destinations[(crate::services::rand01() * destinations.len() as f64) as usize]);
    }
    let now = filetime_now();
    let history = map_telemetry::history(db, HistoryStat::Kills, now - FILETIME_HOUR, now).await.map_err(db_err)?;
    // value1 includes ship and NPC kills; value2 is the NPC subset, not an
    // additional count. value3 contains pod kills. Each committed event counts once.
    let kills: HashMap<_, _> = history.into_iter().map(|row| {
        (row.solar_system_id, row.value1 as f64 + row.value3 as f64)
    }).collect();
    let weight = |id: &i64| 1.0 + kills.get(id).copied().unwrap_or(0.0);
    let total: f64 = destinations.iter().map(&weight).sum();
    let mut draw = crate::services::rand01() * total;
    for &id in &destinations {
        draw -= weight(&id);
        if draw < 0.0 { return Ok(id); }
    }
    // Floating-point subtraction can leave a rounding residue at the upper edge.
    Ok(destinations[destinations.len() - 1])
}
