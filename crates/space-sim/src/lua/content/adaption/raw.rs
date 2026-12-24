//! Frozen node, mission and tier shapes used by shipAdaptionSystem/client/ui/adaptTreeSvc.py.
//! Publisher records remain external; opaque empty predicate families are retained,
//! not interpreted. This module performs no event matching or skill application.

use std::collections::BTreeMap;
use serde::{Deserialize, Serialize};
use serde_json::{Number, Value};

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) enum NodeTier { Root, T1, T2, Ship, T3 }
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) enum Unlock { NotUsed, Material, Mission }

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Node {
    pub node_type: i32,
    pub unlock_type: i32,
    pub target_ship_types: Option<Vec<i32>>,
    pub unlock_skill_id: Option<i32>,
    pub unlock_mission_condition: Option<Mission>,
    #[serde(flatten)] pub fields: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Mission {
    pub event_type: i64,
    pub max_progress: i64,
    pub mission_description: i64,
    pub and_eq_conditions: Option<Vec<Equal>>,
    pub or_eq_conditions: Option<Vec<Equal>>,
    pub and_is_exist_conditions: Option<Vec<Exists>>,
    pub or_is_exist_conditions: Option<Vec<Exists>>,
    // No nonempty range record exists in the authenticated catalogue. Keep its
    // original shape rather than inventing range endpoint names or semantics.
    pub and_range_conditions: Option<Vec<Value>>,
    pub or_range_conditions: Option<Vec<Value>>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Equal {
    pub condition_type: i64,
    pub should_unique_in_period: i64,
    pub value: i64,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Exists { pub condition_type: i64, pub values: Vec<i64> }
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Layout { pub id: i64, pub node_id: u32, pub parent_id: i64 }
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Cost { pub amount: u32, pub item_type_id: i32 }
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Tier {
    pub base_unlock_chips: Option<Vec<Cost>>,
    pub base_unlock_items: Option<Vec<Cost>>,
    pub consume_multiplier: Vec<Number>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Tree {
    pub tree_nodes: Vec<Layout>,
    pub t1_node_consume: Tier,
    pub t2_node_consume: Tier,
    pub t3_node_consume: Tier,
    #[serde(flatten)] pub fields: BTreeMap<String, Value>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Recipe {
    pub chips: BTreeMap<i32, u32>,
    pub items: BTreeMap<i32, u32>,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Purchase {
    pub tier: NodeTier,
    pub unlock: Unlock,
    pub prerequisite: Option<u32>,
    /// Indexed by current purchased level; mission nodes have no paid recipe.
    pub costs: Vec<Recipe>,
    pub max_level: u32,
}
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub(crate) struct Catalogue {
    pub nodes: BTreeMap<u32, Node>,
    pub trees: BTreeMap<u32, Tree>,
    pub node_types: BTreeMap<i32, NodeTier>,
    pub unlock_types: BTreeMap<i32, Unlock>,
    /// One logical business parent for every source-array ordinal, including
    /// repeated layout labels. Roots have no parent.
    pub logical_parents: BTreeMap<u32, Vec<Option<u32>>>,
    pub published_nodes: BTreeMap<u32, Purchase>,
    /// Sorted explicit server-authored NPC hull eligibility retained with the generation.
    pub npc_ship_groups: Vec<i32>,
}
