//! Frozen faction-warfare site terms compiled from authored Lua and JSON.
//! Mirrors factionwarfare/const.py and inSpaceBracket.py capture presentation;
//! layouts, quotas, timers and rewards are original server policy. Static types
//! come from the runtime SDE; eligibility, actor progress and transactions live
//! in Rust gameplay, not this compiler. No foreign-build rooms are supported.
use serde::{Deserialize, Serialize};

mod compiler;
pub(super) use compiler::{retained_data, rebuild, references};
pub(crate) use compiler::decode_retained;

pub(crate) const NAMESPACE: &str = "fw_complexes";
pub(super) const COMPILER_IDENTITY: &str = "fw-complexes-v1";
/// The only supported runtime metadata build for this original package.
const SOURCE_BUILD: i64 = 3_653_293;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Tier { Scout, Small, Medium, Large, Open }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Variant { Navy, Advanced, Open }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Adjacency { FL, SL, BL }

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SiteDefinition {
    pub dungeon_id: i64,
    pub faction_id: i64,
    pub archetype: i64,
    pub tier: Tier,
    pub variant: Variant,
    pub allowed_ships_list: Option<i32>,
    pub denied_fitted_list: Option<i32>,
    pub duration_seconds: i64,
    pub base_lp: i64,
    pub base_vp: i64,
    /// One ship per entry; select its type from the owning faction's resolved group.
    pub npc_groups: Vec<i32>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NpcGroup { pub group_id: i32, pub type_ids: Vec<i32> }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FactionDefinition {
    pub faction_id: i64,
    pub capture_type: i32,
    pub ihub_type: i32,
    pub npc_groups: Vec<NpcGroup>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Distribution {
    pub adjacency: Adjacency,
    /// One site per tier; Navy/Advanced rotates deterministically by generation.
    pub tiers: Vec<Tier>,
    pub lp_numerator: i64,
    pub lp_denominator: i64,
    pub vp_numerator: i64,
    pub vp_denominator: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Layout {
    pub gate_type: i32,
    pub gate_range_attribute: i32,
    pub capture_range_attribute: i32,
    pub landing_distance_m: i64,
    pub inner_offset_m: i64,
    /// Both room centers must keep this distance from every celestial, gate and station.
    /// The authored policy uses four native destiny interest-grid box edges.
    pub celestial_clearance_m: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Defense {
    pub minimum_numerator: i64,
    pub minimum_denominator: i64,
    pub contested_numerator: i64,
    pub contested_denominator: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Definitions {
    pub version: String,
    pub source_build: i64,
    pub provenance: String,
    pub sites: Vec<SiteDefinition>,
    pub factions: Vec<FactionDefinition>,
    pub distribution: Vec<Distribution>,
    pub layout: Layout,
    pub defense: Defense,
    pub respawn_seconds: i64,
    pub untouched_expiry_seconds: i64,
    pub scout_npc_respawn_seconds: i64,
    pub vulnerability_vp: i64,
}
impl Definitions {
    pub(crate) fn site(&self, id: i64) -> Option<&SiteDefinition> {
        self.sites.binary_search_by_key(&id, |site| site.dungeon_id).ok().map(|index| &self.sites[index])
    }
    pub(crate) fn faction(&self, id: i64) -> Option<&FactionDefinition> {
        self.factions.iter().find(|faction| faction.faction_id == id)
    }
    pub(crate) fn distribution(&self, adjacency: Adjacency) -> &Distribution {
        // Compilation admits exactly one entry for each adjacency.
        &self.distribution[match adjacency { Adjacency::FL => 0, Adjacency::SL => 1, Adjacency::BL => 2 }]
    }
    /// Fixed pool, rounded once after multiplying the exact defensive fraction.
    pub(crate) fn lp_pool(&self, site: &SiteDefinition, distribution: &Distribution, defending: bool, vp_score: i64) -> i64 {
        let base = i128::from(site.base_lp) * i128::from(distribution.lp_numerator);
        let denominator = i128::from(distribution.lp_denominator);
        if !defending { return (base / denominator) as i64; }
        if vp_score == 0 { return 0; }
        let defense = &self.defense;
        let contested_n = i128::from(vp_score.clamp(0, self.vulnerability_vp)) * i128::from(defense.contested_numerator);
        let contested_d = i128::from(self.vulnerability_vp) * i128::from(defense.contested_denominator);
        let minimum_n = i128::from(defense.minimum_numerator);
        let minimum_d = i128::from(defense.minimum_denominator);
        let (n, d) = if contested_n * minimum_d >= minimum_n * contested_d { (contested_n, contested_d) } else { (minimum_n, minimum_d) };
        (base * n / (denominator * d)) as i64
    }
    /// Signed system movement before clamping to [0, vulnerability_vp].
    pub(crate) fn vp_delta(&self, site: &SiteDefinition, distribution: &Distribution, defending: bool) -> i64 {
        let n = site.base_vp * distribution.vp_numerator;
        let rounded = (n + distribution.vp_denominator / 2) / distribution.vp_denominator;
        if defending { -rounded } else { rounded }
    }
    /// Stable variation without allocations or a second random-number authority.
    pub(crate) fn select_site(&self, faction: i64, tier: Tier, generation: u64) -> Option<&SiteDefinition> {
        let wanted = if tier == Tier::Open { Variant::Open } else if generation % 2 == 0 { Variant::Navy } else { Variant::Advanced };
        let mut candidates = self.sites.iter().filter(|site| site.faction_id == faction && site.tier == tier && site.variant == wanted);
        let count = candidates.clone().count();
        if count == 0 { return None; }
        candidates.nth((generation / 2 % count as u64) as usize)
    }
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
