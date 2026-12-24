//! Complete frozen catalogue compilation, separate from the historical chip
//! compiler. Client field shapes come from adaptTreeSvc.py and the retained
//! publisher bundle; level limits and logical-parent consistency are approved
//! server policy. Event meanings and passive application belong to consumers.
//! Mission hull selectors and passive target hulls are separate authorities;
//! both must reference valid SDE ships, but need not name the same hull.

use std::collections::BTreeMap;
use anyhow::{ensure, Context, Result};
use super::{parse, raw::*, Bundle, Definitions};
use infinity_sde::Sde;

/// Approved material-node purchase levels; mission nodes grant one level.
const MATERIAL_LEVELS: usize = 5;

fn amounts(costs: &Option<Vec<Cost>>, multiplier: f64) -> Result<BTreeMap<i32, u32>> {
    let mut result = BTreeMap::<i32, u32>::new();
    for cost in costs.iter().flatten() {
        let amount = f64::from(cost.amount) * multiplier;
        ensure!(amount.is_finite() && amount >= 0.0 && amount <= f64::from(u32::MAX), "invalid compiled tier cost");
        let total = result.entry(cost.item_type_id).or_default();
        *total = total.checked_add(amount as u32).context("compiled tier cost overflow")?;
    }
    Ok(result)
}
fn recipes(tier: &Tier) -> Result<Vec<Recipe>> {
    ensure!(tier.consume_multiplier.len() == MATERIAL_LEVELS, "material tier must contain five levels");
    tier.consume_multiplier.iter().map(|number| {
        let multiplier = number.as_f64().context("invalid tier number")?;
        ensure!(multiplier.is_finite() && multiplier >= 0.0, "invalid tier multiplier");
        Ok(Recipe { chips: amounts(&tier.base_unlock_chips, multiplier)?, items: amounts(&tier.base_unlock_items, multiplier)? })
    }).collect()
}

pub(super) fn build(bundle: &Bundle, sde: &Sde, messages: BTreeMap<String, String>, npc_ship_groups: &[i32]) -> Result<Definitions> {
    super::validate_npc_ship_groups(sde, npc_ship_groups)?;
    let mut npc_ship_groups = npc_ship_groups.to_vec();
    npc_ship_groups.sort_unstable();
    // The legacy validator remains the authority for inventory, skill, ship,
    // corporation and currency references, and its quote behaviour is unchanged.
    let mut definitions = super::build(bundle, sde, messages)?;
    let mut catalogue = Catalogue { nodes: BTreeMap::new(), trees: BTreeMap::new(), node_types: BTreeMap::new(), unlock_types: BTreeMap::new(), logical_parents: BTreeMap::new(), published_nodes: BTreeMap::new(), npc_ship_groups };
    let mut published_occurrences = BTreeMap::<u32, Vec<(u32, usize)>>::new();
    for row in bundle.records("shipadaptionnodetypes")? {
        let kind: super::NodeType = parse(&row.data)?;
        let tier = match kind.name.as_str() {
            "Root" => NodeTier::Root, "T1" => NodeTier::T1, "T2" => NodeTier::T2,
            "Ship" => NodeTier::Ship, "T3" => NodeTier::T3,
            _ => anyhow::bail!("unknown node tier"),
        };
        catalogue.node_types.insert(row.key.parse()?, tier);
    }
    for row in bundle.records("shipadaptionnodeunlocktypes")? {
        let kind: super::NodeType = parse(&row.data)?;
        let unlock = match kind.name.as_str() {
            "Not Use" => Unlock::NotUsed, "Material" => Unlock::Material, "Mission" => Unlock::Mission,
            _ => anyhow::bail!("unknown node unlock type"),
        };
        catalogue.unlock_types.insert(row.key.parse()?, unlock);
    }
    for row in bundle.records("shipadaptionnodes")? {
        let node: Node = parse(&row.data)?;
        if let Some(task) = &node.unlock_mission_condition {
            super::tasks::validate_mission(task).with_context(|| format!("mission node {}", row.key))?;
            for source in task.and_eq_conditions.iter().flatten().filter(|condition| {
                matches!(condition.condition_type, super::tasks::SOURCE_HULL | super::tasks::ECM_SOURCE_HULL)
            }) {
                let hull = i32::try_from(source.value)?;
                super::item(sde, hull)?;
                ensure!(sde.types.get(hull).and_then(|ty| ty.category_id) == Some(infinity_core::consts::CATEGORY_SHIP),
                    "mission source type is not a ship for node {}", row.key);
            }
        }
        ensure!(catalogue.nodes.insert(row.key.parse()?, node).is_none(), "duplicate business node");
    }
    for row in bundle.records("shipadaptiontrees")? {
        let tree_id = row.key.parse()?;
        let tree: Tree = parse(&row.data)?;
        let tiers = tree.tree_nodes.iter().map(|layout| {
            let node = catalogue.nodes.get(&layout.node_id).context("missing node")?;
            catalogue.node_types.get(&node.node_type).copied().context("missing tier")
        }).collect::<Result<Vec<_>>>()?;
        let parents = super::topology::parents(&tree, &tiers)?;
        if definitions.published_tree(tree_id) {
            for (ordinal, ((layout, &tier), &prerequisite)) in tree.tree_nodes.iter().zip(&tiers).zip(&parents).enumerate() {
                if tier == NodeTier::Root { continue; }
                let node = &catalogue.nodes[&layout.node_id];
                let unlock = *catalogue.unlock_types.get(&node.unlock_type).context("missing unlock type")?;
                let (costs, max_level) = match unlock {
                    Unlock::Material => {
                        let schedule = match tier {
                            NodeTier::T1 => &tree.t1_node_consume,
                            NodeTier::T2 => &tree.t2_node_consume,
                            NodeTier::T3 => &tree.t3_node_consume,
                            _ => anyhow::bail!("material node has no tier schedule"),
                        };
                        (recipes(schedule)?, u32::try_from(MATERIAL_LEVELS)?)
                    }
                    Unlock::Mission => {
                        ensure!(node.unlock_mission_condition.is_some(), "mission node has no mission");
                        (Vec::new(), 1)
                    }
                    Unlock::NotUsed => anyhow::bail!("published non-root node has no unlock policy"),
                };
                let purchase = Purchase { tier, unlock, prerequisite, costs, max_level };
                let occurrences = published_occurrences.entry(layout.node_id).or_default();
                occurrences.push((tree_id, ordinal));
                if let Some(previous) = catalogue.published_nodes.get(&layout.node_id) {
                    ensure!(previous == &purchase, "conflicting published occurrences for business node {}: {occurrences:?}", layout.node_id);
                } else { catalogue.published_nodes.insert(layout.node_id, purchase); }
            }
        }
        catalogue.logical_parents.insert(tree_id, parents);
        ensure!(catalogue.trees.insert(tree_id, tree).is_none(), "duplicate tree");
    }
    definitions.raw = Some(catalogue);
    Ok(definitions)
}
