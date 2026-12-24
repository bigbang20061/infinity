//! Descriptor-driven adaptation snapshots and ordered client notices.
//! Persistent chip rows are overlaid on the retained immutable catalogue, including
//! zero balances. Unknown persisted types are treated as an invariant failure.

use {infinity_storage::dao::ship_adaption::Snapshot, crate::{lua::content::{adaption::Definitions, protocol::{self, Chip, Identity, Response}}}}; use infinity_service::call::{CallError, db_err};
use marshal::Value;

pub(crate) fn chips(definitions: &Definitions, snapshot: &Snapshot) -> Result<Vec<Chip>, CallError> {
    let mut result = Vec::with_capacity(definitions.chip_types().len());
    let mut rows = snapshot.chips.iter().peekable();
    for &type_id in definitions.chip_types() {
        if rows.peek().is_some_and(|row| row.type_id < type_id) {
            return Err(db_err(anyhow::anyhow!("persisted adaptation type absent from catalogue")));
        }
        let quantity = if rows.peek().is_some_and(|row| row.type_id == type_id) {
            rows.next().expect("peeked row").balance
        } else { 0 };
        result.push(Chip { type_id, quantity });
    }
    if rows.next().is_some() { return Err(db_err(anyhow::anyhow!("persisted adaptation type absent from catalogue"))); }
    Ok(result)
}

pub(crate) fn user(definitions: &Definitions, snapshot: &Snapshot, user: i64, character: i64) -> Result<String, CallError> {
    let chips = chips(definitions, snapshot)?;
    protocol::encode_content_text(Response::User { identity: Identity { user, character }, chips: &chips }).map_err(db_err)
}

/// A changed-node response deliberately contains that node only: the client reads index zero.
pub(crate) fn tree(definitions: &Definitions, snapshot: &infinity_storage::dao::ship_adaption::FullSnapshot, user: i64, character: i64, tree: u32, changed: Option<u32>, consumed: &[protocol::ConsumedChip]) -> Result<String, CallError> {
    if definitions.catalogue().is_none() {
        return protocol::encode_content_text(Response::Tree { identity: Identity { user, character }, tree, nodes: &[], consumed }).map_err(db_err);
    }
    let layout = definitions.tree(tree).ok_or_else(|| db_err(anyhow::anyhow!("missing adaptation tree")))?;
    let mut nodes = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for occurrence in &layout.tree_nodes {
        let node = occurrence.node_id;
        if definitions.purchase(node).is_none() { continue; }
        if changed.is_some_and(|changed| changed != node) || !seen.insert(node) { continue; }
        let level = snapshot.nodes.iter().find(|row| row.node_id == i64::from(node)).map(|row| row.level);
        let progress = snapshot.missions.iter().find(|row| row.node_id == i64::from(node) && !row.completed).map(|row| row.progress);
        let level = level.unwrap_or_else(|| progress.map(|value| if value == 1 { PROGRESS_ONE } else { value }).unwrap_or(NO_UPGRADE));
        nodes.push(protocol::Node { node, level: u32::try_from(level).map_err(db_err)? });
    }
    protocol::encode_content_text(Response::Tree { identity: Identity { user, character }, tree, nodes: &nodes, consumed }).map_err(db_err)
}

/// Client `adaptTreeSvc.py` sentinels distinguish a locked node and progress of one.
const NO_UPGRADE: i64 = 9_999_999;
const PROGRESS_ONE: i64 = 9_999_998;

pub(crate) fn missions(snapshot: &infinity_storage::dao::ship_adaption::FullSnapshot, user: i64, character: i64) -> Result<String, CallError> {
    let mut missions = Vec::with_capacity(snapshot.missions.len());
    let mut active = None;
    for row in &snapshot.missions {
        let node = u32::try_from(row.node_id).map_err(db_err)?;
        if row.active { active = Some(node); }
        missions.push(protocol::Mission { node, status: if row.completed { protocol::MissionStatus::Unlocked } else { protocol::MissionStatus::Progress(u32::try_from(row.progress).map_err(db_err)?) } });
    }
    protocol::encode_content_text(Response::Mission { identity: Identity { user, character }, missions: &missions, active }).map_err(db_err)
}

pub(crate) fn node_tree(definitions: &Definitions, node: u32) -> Result<u32, CallError> {
    definitions.catalogue().and_then(|catalogue| catalogue.trees.iter()
        .find(|(id, tree)| definitions.published_tree(**id) && tree.tree_nodes.iter().any(|row| row.node_id == node)).map(|(id, _)| *id))
        .ok_or_else(|| db_err(anyhow::anyhow!("published node has no tree")))
}

pub(crate) fn notice<X>(outbox: &mut crate::db::outbox::Outbox<X>, event: &str, text: String) {
    outbox.notify_client(event, vec![Value::str(text)]);
}
