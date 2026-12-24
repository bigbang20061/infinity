//! Startup militia mappings and warzone membership for factionwarfare clients.
//! Reads native warzonespositiondata, systems and factions once through the loader.
//! Headquarters remain faction home systems; capture progression is not static data.
use std::collections::BTreeMap;
use anyhow::{ensure, Result};
use serde::Deserialize;
use infinity_core::consts::{FACTION_AMARR, FACTION_MINMATAR, FACTION_CALDARI, FACTION_GALLENTE, FACTION_GURISTAS, FACTION_ANGEL_CARTEL, WARFARE_FACTIONS};
use crate::{map::Map, corporations::NpcCorporations};

/// Client facwarCommon.GetSpecialStationEnlistmentFactions / stationFulcrumZarzakh.
const FULCRUM: i64 = 60015187;
/// Client warzone identifiers; association is server policy matching the two empire conflicts.
const WARZONE_AMARR_MINMATAR: i64 = 1;
const WARZONE_CALDARI_GALLENTE: i64 = 2;
/// Native warzonespositiondata catalogue cardinalities.
const WARZONE_COUNTS: [(i64, usize); 2] = [(WARZONE_AMARR_MINMATAR, 70), (WARZONE_CALDARI_GALLENTE, 89)];
#[derive(Deserialize)]
struct NativeZone { #[serde(rename="_key")] id: i64, systems: BTreeMap<String, serde_json::Value> }
#[derive(Deserialize)]
struct NativeFaction { #[serde(rename="_key")] id: i64, #[serde(rename="militiaCorporationID")] militia: Option<i64> }
pub struct Warzone { pub id: i64, pub factions: [i64; 2], pub pirate: i64, pub systems: Vec<i64> }
pub struct Definitions { zones: BTreeMap<i64, Warzone>, systems: BTreeMap<i64, i64>, militias: BTreeMap<i64, i64> }
impl Definitions {
    pub fn from_rows(zones: Vec<String>, factions: Vec<String>, map: &Map) -> Result<Self> {
        let mut result = Self { zones: BTreeMap::new(), systems: BTreeMap::new(), militias: BTreeMap::new() };
        for text in factions {
            let row: NativeFaction = serde_json::from_str(&text)?;
            if WARFARE_FACTIONS.contains(&row.id) {
                let militia = row.militia.filter(|id| *id > 0).ok_or_else(|| anyhow::anyhow!("missing militia corporation for {}", row.id))?;
                ensure!(result.militias.insert(row.id, militia).is_none(), "duplicate militia faction");
            }
        }
        ensure!(result.militias.len() == WARFARE_FACTIONS.len(), "missing militia factions");
        for text in zones {
            let row: NativeZone = serde_json::from_str(&text)?;
            let (factions, pirate) = match row.id {
                WARZONE_AMARR_MINMATAR => ([FACTION_AMARR, FACTION_MINMATAR], FACTION_ANGEL_CARTEL),
                WARZONE_CALDARI_GALLENTE => ([FACTION_CALDARI, FACTION_GALLENTE], FACTION_GURISTAS),
                _ => anyhow::bail!("unknown warzone {}", row.id),
            };
            let mut systems = Vec::with_capacity(row.systems.len());
            for key in row.systems.keys() {
                let system: i64 = key.parse()?;
                ensure!(map.is_enabled_system(system), "disabled or missing warzone system {system}");
                ensure!(map.system(system).and_then(|s| s.faction_id).is_some_and(|f| factions.contains(&f)), "invalid initial occupier for {system}");
                ensure!(result.systems.insert(system, row.id).is_none(), "duplicate warzone system {system}");
                systems.push(system);
            }
            systems.sort_unstable();
            ensure!(result.zones.insert(row.id, Warzone { id: row.id, factions, pirate, systems }).is_none(), "duplicate warzone");
        }
        ensure!(result.zones.len() == WARZONE_COUNTS.len() && WARZONE_COUNTS.iter().all(|(id, count)| result.zones.get(id).is_some_and(|z| z.systems.len() == *count)), "unexpected native warzone catalogue");
        Ok(result)
    }
    pub fn warzones(&self) -> impl Iterator<Item=&Warzone> { self.zones.values() }
    pub fn warzone(&self, system: i64) -> Option<&Warzone> { self.systems.get(&system).and_then(|id| self.zones.get(id)) }
    pub fn for_faction(&self, faction: i64) -> Option<&Warzone> { self.zones.values().find(|z| z.factions.contains(&faction) || z.pirate == faction) }
    pub fn militia_corporation(&self, faction: i64) -> Option<i64> { self.militias.get(&faction).copied() }
    pub fn faction_for_militia_corporation(&self, corp: i64) -> Option<i64> { self.militias.iter().find_map(|(&f, &c)| (c == corp).then_some(f)) }
    pub fn can_enlist_at_station(&self, map: &Map, corps: &NpcCorporations, station: i64, faction: i64) -> bool {
        if !self.militias.contains_key(&faction) { return false; }
        if station == FULCRUM { return [FACTION_GURISTAS, FACTION_ANGEL_CARTEL].contains(&faction); }
        map.station(station).and_then(|s| s.owner_id).and_then(|owner| corps.get(owner)).and_then(|c| c.faction_id) == Some(faction)
    }
}

#[cfg(feature = "test-support")]
pub mod testing;
