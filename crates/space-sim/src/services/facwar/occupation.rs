//! Coherent occupation snapshots, adjacency and native wire values.
//! Mirrors factionwarfare/occupationState.py and victoryPointState.py.
//! Uses saved fw_systems and the startup map graph; no capture simulation here.
use std::collections::{BTreeMap, BTreeSet};
use infinity_sde::Sde;
use infinity_storage::dao::facwar::systems::System;
use marshal::Value;
/// factionwarfare.const.DEFAULT_VICTORY_POINTS_THRESHOLD.
pub(crate) const VICTORY_THRESHOLD: i64 = 75000;
/// factionwarfare.const adjacency state strings.
const FRONTLINE: &str = "FL";
const SECONDLINE: &str = "SL";
const BACKLINE: &str = "BL";
/// appConst.facwarSolarSystemUpgradeThresholds and facWarSolarSystemMaxLevel.
const LP_THRESHOLDS: [i64; 7] = [0, 40000, 60000, 90000, 140000, 200000, 300000];
const MAX_LEVEL: i64 = 5;
/// Server zone-points policy: one base point plus at most five upgrade points.
const MAX_SYSTEM_POINTS: i64 = 6;
pub(crate) type Snapshot = BTreeMap<i64, System>;
pub(crate) async fn snapshot(ex: &(impl infinity_storage::Executor + ?Sized)) -> Result<Snapshot, infinity_storage::Error> {
    Ok(infinity_storage::dao::facwar::systems::all(ex).await?.into_iter().map(|r| (r.system_id, r)).collect())
}
pub(crate) fn frontlines(sde: &Sde, rows: &Snapshot) -> BTreeSet<i64> {
    rows.values().filter(|r| sde.map.jumps(r.system_id).iter().any(|id| rows.get(id).is_some_and(|other| other.occupier_id != r.occupier_id))).map(|r| r.system_id).collect()
}
pub(crate) fn occupation(sde: &Sde, rows: &Snapshot, system: i64) -> Value {
    with_frontlines(sde, rows, system, &frontlines(sde, rows))
}
fn with_frontlines(sde: &Sde, rows: &Snapshot, system: i64, frontline: &BTreeSet<i64>) -> Value {
    let Some(row) = rows.get(&system) else { return Value::None; };
    occupation_row(sde, row, adjacency(sde, frontline, system))
}
pub(crate) fn adjacency(sde: &Sde, frontline: &BTreeSet<i64>, system: i64) -> &'static str {
    if frontline.contains(&system) { FRONTLINE } else if sde.map.jumps(system).iter().any(|id| frontline.contains(id)) { SECONDLINE } else { BACKLINE }
}
pub(crate) fn occupation_row(sde: &Sde, row: &System, adjacency: &str) -> Value {
    let Some(zone) = sde.facwar.warzone(row.system_id) else { return Value::None; };
    Value::reduce("factionwarfare.occupationState.OccupationState", vec![Value::Int(row.occupier_id), Value::str(adjacency), Value::list(zone.factions.map(Value::Int)), Value::Int(zone.pirate), row.date_taken.map(Value::Int).unwrap_or(Value::None)], None)
}
pub(crate) fn victory(row: &System) -> Value { Value::reduce("factionwarfare.victoryPointState.VictoryPointState", vec![Value::Int(row.vp_score), Value::Int(row.vp_threshold)], None) }
pub(crate) fn all(sde: &Sde, rows: &Snapshot) -> Value {
    let frontline = frontlines(sde, rows);
    Value::Dict(sde.facwar.warzones().map(|zone| (Value::Int(zone.id), Value::Dict(zone.systems.iter().map(|&id| (Value::Int(id), with_frontlines(sde, rows, id, &frontline))).collect()))).collect())
}
pub(crate) fn upgrade(lp: i64) -> i64 {
    if lp >= LP_THRESHOLDS[LP_THRESHOLDS.len()-1] { return MAX_LEVEL; }
    LP_THRESHOLDS.iter().take_while(|&&threshold| lp >= threshold).count().saturating_sub(1) as i64
}
pub(crate) fn zone_info(sde: &Sde, rows: &Snapshot, faction: i64) -> Option<Value> {
    let zone = sde.facwar.for_faction(faction)?;
    let owned: Vec<_> = zone.systems.iter().filter_map(|id| rows.get(id)).filter(|r| r.occupier_id == faction).collect();
    Some(infinity_service::values::keyval(vec![
        ("systemUpgradeLevel", Value::Dict(owned.iter().map(|r| (Value::Int(r.system_id), Value::Int(upgrade(r.system_lp)))).collect())),
        ("factionPoints", Value::Int(owned.iter().map(|r| 1 + upgrade(r.system_lp)).sum())),
        ("maxWarZonePoints", Value::Int(MAX_SYSTEM_POINTS * zone.systems.len() as i64)),
    ]))
}
