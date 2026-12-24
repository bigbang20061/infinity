//! Coordinate-free ordered tree construction from adaptTreeSvc._GetTreeData.
//! Layout labels are compared, never used as object identity. Connectors and
//! late reparenting are preserved until logical parents are frozen. No UI state
//! or persistent character data is read here.

use anyhow::{ensure, Context, Result};
use super::raw::{NodeTier, Tree};

struct Object { parent: Option<usize>, tier: Option<NodeTier>, ordinal: Option<usize> }
fn push(objects: &mut Vec<Object>, parent: Option<usize>, tier: Option<NodeTier>, ordinal: Option<usize>) -> usize {
    let id = objects.len();
    objects.push(Object { parent, tier, ordinal });
    id
}

pub(super) fn parents(tree: &Tree, tiers: &[NodeTier]) -> Result<Vec<Option<u32>>> {
    let mut objects = Vec::new();
    let mut occurrences = Vec::with_capacity(tree.tree_nodes.len());
    let (mut root, mut previous, mut ship_connector) = (None, None, None);
    for (ordinal, (layout, &kind)) in tree.tree_nodes.iter().zip(tiers).enumerate() {
        let object;
        if layout.parent_id == super::ROOT_PARENT {
            ensure!(root.is_none() && kind == NodeTier::Root, "invalid ordered tree root");
            object = push(&mut objects, None, Some(kind), Some(ordinal));
            root = Some(object);
            previous = Some(object);
        } else {
            let r = root.context("tree occurrence precedes root")?;
            let p = previous.context("missing previous general node")?;
            match kind {
                NodeTier::T1 | NodeTier::T2 | NodeTier::T3 => {
                    let parent = if objects[p].tier == Some(NodeTier::Root)
                        || layout.parent_id == tree.tree_nodes[objects[r].ordinal.context("root ordinal")?].id {
                        // Three visual connectors have the same logical ancestor.
                        push(&mut objects, Some(r), None, None)
                    } else { p };
                    object = push(&mut objects, Some(parent), Some(kind), Some(ordinal));
                    previous = Some(object);
                }
                NodeTier::Ship => {
                    let previous_ordinal = objects[p].ordinal.context("previous ordinal")?;
                    if layout.parent_id == tree.tree_nodes[previous_ordinal].id {
                        let connector = push(&mut objects, Some(p), None, None);
                        ship_connector = Some(connector);
                        object = push(&mut objects, Some(connector), Some(kind), Some(ordinal));
                        previous = Some(object);
                    } else {
                        let parent = objects[p].parent.context("ship has no general parent")?;
                        let connector = match objects[parent].tier {
                            Some(NodeTier::T1 | NodeTier::T2 | NodeTier::T3) => {
                                let connector = push(&mut objects, Some(parent), None, None);
                                objects[p].parent = Some(connector);
                                ship_connector = Some(connector);
                                connector
                            }
                            None => ship_connector.context("missing shared ship connector")?,
                            _ => anyhow::bail!("unsupported ordered ship branch"),
                        };
                        object = push(&mut objects, Some(connector), Some(kind), Some(ordinal));
                    }
                }
                NodeTier::Root => anyhow::bail!("non-root root occurrence"),
            }
        }
        occurrences.push(object);
    }
    ensure!(root.is_some(), "missing ordered tree root");
    let mut result = Vec::with_capacity(occurrences.len());
    for object in occurrences {
        let mut parent = objects[object].parent;
        let mut steps = 0;
        while let Some(index) = parent {
            steps += 1;
            ensure!(steps <= objects.len(), "ordered tree cycle");
            if objects[index].tier.is_some() { break; }
            parent = objects[index].parent;
        }
        result.push(parent.and_then(|index| {
            if objects[index].tier == Some(NodeTier::Root) { None }
            else { objects[index].ordinal.map(|ordinal| tree.tree_nodes[ordinal].node_id) }
        }));
    }
    Ok(result)
}
