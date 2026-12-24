//! Post-commit cache invalidation for ui/services/structure/structureDirectory.py.
//! Uses game.structures and the online pilot registry; no offline mail.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Event { State, Name, Transfer(i64), Removed, Metadata }

pub(super) fn publish(world:&World, r:&Structure, event:Event) {
    for session in world.online_sessions() {
        let pilot=session.character_id;
        let owner=session.corporation_id==Some(r.owner_corp_id)
            || matches!(event,Event::Transfer(old) if session.corporation_id==Some(old));
        let local=session.system_id==Some(r.solar_system_id);
        if owner {world.notify_pilot(pilot,"OnCorporationStructuresUpdated",vec![]);}
        if local && matches!(event,Event::Transfer(_)|Event::State|Event::Removed) {
            world.notify_pilot(pilot,"OnDockingAccessChangedForCurrentSolarSystem",vec![]);
        }
        if !owner && !local { continue; }
        let id=Value::Int(r.structure_id);
        match event {
            Event::State=>world.notify_pilot(pilot,"OnStructureStateChanged",vec![Value::Int(r.solar_system_id),id,Value::Int(r.state)]),
            Event::Removed=>world.notify_pilot(pilot,"OnStructureRemovedFromSpace",vec![id]),
            Event::Name=>world.notify_pilot(pilot,"OnCfgDataChanged",vec![Value::str("evelocations"),Value::tuple([
                id,Value::unicode(r.name.clone()),Value::Float(r.x),Value::Float(r.y),Value::Float(r.z),Value::None])]),
            Event::Transfer(_)|Event::Metadata=>(),
        }
    }
}
