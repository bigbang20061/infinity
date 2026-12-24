//! Visibility for `eve/client/script/ui/services/structure/structureDirectory.py`.
//! Combines game.structures with the live character, session location and profile
//! permissions. A visible map object does not imply working docking facilities.

use super::deployment;
use crate::client::Client;
use infinity_service::call::{CallResult, notify_error};
use infinity_service::structure_profiles::{dockable_profile_ids, load_subject};
use infinity_storage::dao::structures::state::{self, Structure};
use marshal::Value;
use std::collections::BTreeSet;

mod wire;

pub(in crate::services) enum Query {
    Corporation,
    Region,
    System(i64),
    Requested(Vec<i64>),
    Map(i64),
    Info(i64),
    Description(i64),
}

// No state offers a working Dock command, even if a core has been installed.
const DOCKING_ENABLED: bool = false;

fn is_dockable_state(row: &Structure) -> bool {
    DOCKING_ENABLED && row.state == 110 && row.core_item_id.is_some()
}

#[derive(Default)]
struct Viewer {
    owner: Option<i64>,
    in_space: Option<i64>,
    profiles: BTreeSet<i64>,
}

impl Viewer {
    fn observes(&self, row: &Structure) -> bool {
        self.owner == Some(row.owner_corp_id) || self.in_space == Some(row.solar_system_id)
    }

    fn permits(&self, row: &Structure, docking: bool) -> bool {
        let granted = self.profiles.contains(&row.profile_id);
        if docking { granted && is_dockable_state(row) } else { granted || self.observes(row) }
    }
}

impl Query {
    fn docking(&self) -> bool {
        matches!(self, Self::Region | Self::System(_) | Self::Requested(_))
    }

    fn reply(&self, rows: &[Structure], viewer: &Viewer) -> Value {
        let mut visible = rows.iter().filter(|row| viewer.permits(row, self.docking()));
        match self {
            Self::Corporation => wire::listing(rows.iter().filter(|r| viewer.owner == Some(r.owner_corp_id)), true),
            Self::Region => wire::listing(visible, false),
            Self::System(_) | Self::Requested(_) => Value::list(visible.map(|r| Value::Int(r.structure_id))),
            Self::Map(_) => Value::list(visible.map(wire::location)),
            Self::Info(_) => visible.next().map(|r| wire::info(r, viewer.owner == Some(r.owner_corp_id))).unwrap_or(Value::None),
            Self::Description(_) => Value::unicode(visible.next().map_or("", |r| r.description.as_str())),
        }
    }
}

pub(in crate::services) async fn read(c: &Client, query: Query) -> CallResult {
    let empty = || Ok(query.reply(&[], &Viewer::default()));
    let docking = query.docking();
    if docking && !DOCKING_ENABLED { return empty(); }
    let Some(character) = c.session.int("charid") else { return empty() };
    let Some(subject) = load_subject(&c.db, character).await? else { return empty() };
    let mut viewer = Viewer {
        owner: subject.is_live_player_corp.then_some(subject.corporation_id),
        // solarsystemid2 also includes docked characters.
        in_space: c.session.int("solarsystemid"),
        profiles: BTreeSet::new(),
    };
    let rows = match &query {
        Query::Corporation => {
            let Some(owner) = viewer.owner else { return empty() };
            state::by_owner(&c.db, owner).await?
        }
        Query::Region => {
            let Some(region) = c.session.int("regionid") else { return empty() };
            let systems: Vec<_> = c.sde.map.systems().filter(|s| s.region_id == Some(region)).map(|s| s.solar_system_id).collect();
            state::by_systems(&c.db, &systems).await?
        }
        Query::Requested(ids) => state::by_ids(&c.db, ids).await?,
        Query::System(id) | Query::Map(id) => state::by_system(&c.db, *id).await?,
        Query::Info(id) | Query::Description(id) => state::get(&c.db, *id).await?.into_iter().collect(),
    };
    let candidates: Vec<_> = rows.iter()
        .filter(|r| if docking { is_dockable_state(r) } else { !viewer.observes(r) })
        .map(|r| (r.owner_corp_id, r.profile_id)).collect();
    if !candidates.is_empty() {
        viewer.profiles = dockable_profile_ids(&c.db, &subject, &candidates).await?;
    }
    Ok(query.reply(&rows, &viewer))
}

pub(in crate::services) async fn set_description(c: &Client, id: i64, text: Option<&str>) -> CallResult {
    let text = text.ok_or_else(|| notify_error(infinity_core::messages::structures::UNAVAILABLE))?;
    deployment::set_description(c, id, text).await?;
    Ok(Value::None)
}

#[cfg(all(test, feature = "tests-services"))]
mod tests;
