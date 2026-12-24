//! structureServices and structureDirectory invalidations from committed bindings.
//! The pilot registry currently carries only station locations, not separate structure IDs.
use crate::space::World;
use infinity_storage::dao::structures::bindings::AffectedStructure;
use marshal::Value;
use std::collections::BTreeSet;

pub(crate) struct AccessChange {
    structures: BTreeSet<i64>,
    systems: BTreeSet<i64>,
}

impl AccessChange {
    pub(crate) fn new(affected: &[AffectedStructure], docking_profiles: &BTreeSet<i64>) -> Self {
        Self {
            structures: affected.iter().map(|a| a.structure_id).collect(),
            systems: affected.iter().filter(|a| docking_profiles.contains(&a.profile_id)).map(|a| a.solar_system_id).collect(),
        }
    }

    pub(crate) fn publish(self, world: &World) {
        for session in world.online_sessions() {
            if let Some(id) = session.station_id.filter(|id| self.structures.contains(id)) {
                world.notify_pilot(session.character_id, "OnStructureServiceChanged", vec![Value::Int(id)]);
            }
            if session.system_id.is_some_and(|id| self.systems.contains(&id)) {
                world.notify_pilot(session.character_id, "OnDockingAccessChangedForCurrentSolarSystem", vec![]);
            }
        }
    }
}
