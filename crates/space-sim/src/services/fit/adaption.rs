//! Persisted hull-scoped adaptation passive sources for the shared fit pipeline.
//! Mirrors shipAdaptionSystem/client/ui/adaptTreeSvc.py node unlocks. Durable
//! levels come from the adaptation subject snapshot; definitions come from its
//! exact retained in-memory package, including when Lua execution is disabled.
//! Sources grant neither training/SP nor fitting permissions. Missing explicit
//! target hulls grant nothing; mission progress is never a purchased level.

use std::{collections::BTreeMap, sync::Arc};
use infinity_service::call::{db_err, CallError};
use infinity_storage::{dao::ship_adaption, Executor};
use crate::lua::content::adaption::Definitions;

/// One purchased node's passive contribution, before selecting the hull.
#[derive(Clone)]
pub(crate) struct Source {
    pub(crate) skill_type: i32,
    level: i32,
    hulls: Arc<[i32]>,
}

/// Retained independently of ordinary skills and their timed permissions.
#[derive(Clone, Default)]
pub(crate) struct Inputs {
    pub(crate) revision: i64,
    pub(crate) sources: Vec<Source>,
}

impl Inputs {
    /// Cold publication only: collapse duplicates for the evaluated owner hull.
    pub(super) fn levels(&self, hull: Option<i32>) -> BTreeMap<i32, i32> {
        let mut levels = BTreeMap::new();
        let Some(hull) = hull else { return levels };
        for source in &self.sources {
            if source.hulls.contains(&hull) {
                let level = levels.entry(source.skill_type).or_insert(0);
                *level = (*level).max(source.level);
            }
        }
        levels
    }
}

pub(super) async fn load(ex: &(impl Executor + ?Sized), owner: i64) -> Result<Inputs, CallError> {
    let snapshot = ship_adaption::full_snapshot(ex, owner).await.map_err(db_err)?;
    let revision = snapshot.ledger.revision();
    if snapshot.nodes.is_empty() { return Ok(Inputs { revision, sources: Vec::new() }); }
    let subject = snapshot.ledger.subject.as_ref()
        .ok_or_else(|| db_err(anyhow::anyhow!("adaptation nodes have no retained subject")))?;
    let definitions = crate::lua::retained_adaption(&subject.content_namespace, &subject.content_version)?;
    Ok(Inputs { revision, sources: compile(&definitions, &snapshot.nodes)? })
}

fn compile(definitions: &Definitions, nodes: &[ship_adaption::nodes::Node]) -> Result<Vec<Source>, CallError> {
    let mut sources = Vec::new();
    for row in nodes {
        let id = u32::try_from(row.node_id).map_err(db_err)?;
        let purchase = definitions.purchase(id)
            .ok_or_else(|| db_err(anyhow::anyhow!("unpublished persisted adaptation node {id}")))?;
        if row.level <= 0 || row.level > i64::from(purchase.max_level) {
            return Err(db_err(anyhow::anyhow!("invalid persisted adaptation level for node {id}")));
        }
        let node = definitions.node(id)
            .ok_or_else(|| db_err(anyhow::anyhow!("missing persisted adaptation definition {id}")))?;
        if let (Some(skill_type), Some(hulls)) = (node.unlock_skill_id, node.target_ship_types.as_ref()) {
            if !hulls.is_empty() {
                sources.push(Source { skill_type, level: i32::try_from(row.level).map_err(db_err)?, hulls: Arc::from(hulls.as_slice()) });
            }
        }
    }
    Ok(sources)
}

#[cfg(all(test, feature = "tests-effects"))] mod tests;
