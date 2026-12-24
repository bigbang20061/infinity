//! Closed Lua compilation and authenticated retained FW definitions.
//! Resolves entity-group members from startup SDE without publication filtering;
//! retained rows freeze those members and never consult a later SDE roster.
use super::*;
use infinity_config::lua::LuaConfig;
use infinity_core::consts::CATEGORY_ENTITY;
use infinity_sde::Sde;
use mlua::{Lua, Table, Value};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Retained { authored: Vec<u8>, compiled: Definitions }

fn enumeration<T: serde::de::DeserializeOwned>(table: &Table, key: &str) -> mlua::Result<T> {
    let value: String = table.get(key)?;
    serde_json::from_value(serde_json::Value::String(value)).map_err(mlua::Error::external)
}
fn sequence<T: mlua::FromLua>(table: &Table, key: &str) -> mlua::Result<Vec<T>> {
    table.get::<Table>(key)?.sequence_values::<T>().collect()
}
fn tier_list(table: &Table) -> mlua::Result<Vec<Tier>> {
    sequence::<String>(table, "tiers")?.into_iter().map(|value| serde_json::from_value(serde_json::Value::String(value)).map_err(mlua::Error::external)).collect()
}

pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig, sde: Option<&Sde>, frozen: Option<&Definitions>) -> mlua::Result<Definitions> {
    let input = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    let input = crate::lua::json::decode(lua, input, NAMESPACE, 0)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local input = ...; local policy = (function()\n{source}\nend)(); return policy.Compile(input)");
    let Value::Table(result) = super::super::policy::run_closed(lua, &wrapper, config, (input,), None)? else {
        return Err(mlua::Error::runtime("invalid compiled FW content"));
    };
    let layout: Table = result.get("layout")?;
    let defense: Table = result.get("defense")?;
    let mut definitions = Definitions {
        version: result.get("version")?, source_build: result.get("source_build")?, provenance: result.get("provenance")?,
        respawn_seconds: result.get("respawn_seconds")?, untouched_expiry_seconds: result.get("untouched_expiry_seconds")?,
        scout_npc_respawn_seconds: result.get("scout_npc_respawn_seconds")?, vulnerability_vp: result.get("vulnerability_vp")?,
        layout: Layout { gate_type: layout.get("gate_type")?, gate_range_attribute: layout.get("gate_range_attribute")?, capture_range_attribute: layout.get("capture_range_attribute")?, landing_distance_m: layout.get("landing_distance_m")?, inner_offset_m: layout.get("inner_offset_m")?, celestial_clearance_m: layout.get("celestial_clearance_m")? },
        defense: Defense { minimum_numerator: defense.get("minimum_numerator")?, minimum_denominator: defense.get("minimum_denominator")?, contested_numerator: defense.get("contested_numerator")?, contested_denominator: defense.get("contested_denominator")? },
        sites: Vec::new(), factions: Vec::new(), distribution: Vec::new(),
    };
    for faction in sequence::<Table>(&result, "factions")? {
        let faction_id = faction.get("faction_id")?;
        let mut npc_groups = Vec::new();
        for group_id in sequence::<i32>(&faction, "npc_group_ids")? {
            let type_ids = if let Some(sde) = sde {
                if sde.types.group(group_id).and_then(|group| group.category_id) != Some(CATEGORY_ENTITY) {
                    return Err(mlua::Error::runtime("FW NPC group is not CATEGORY_ENTITY"));
                }
                let mut types = sde.types.group_types(group_id).to_vec();
                if types.is_empty() || types.iter().any(|id| sde.types.get(*id).is_none_or(|ty| ty.category_id != Some(CATEGORY_ENTITY))) {
                    return Err(mlua::Error::runtime("FW NPC group has no valid entity roster"));
                }
                types.sort_unstable();
                types
            } else {
                frozen.and_then(|definitions| definitions.faction(faction_id)).and_then(|faction| faction.npc_groups.iter().find(|group| group.group_id == group_id)).map(|group| group.type_ids.clone())
                    .ok_or_else(|| mlua::Error::runtime("missing frozen FW NPC roster"))?
            };
            npc_groups.push(NpcGroup { group_id, type_ids });
        }
        definitions.factions.push(FactionDefinition { faction_id, capture_type: faction.get("capture_type")?, ihub_type: faction.get("ihub_type")?, npc_groups });
    }
    for site in sequence::<Table>(&result, "sites")? {
        definitions.sites.push(SiteDefinition {
            dungeon_id: site.get("dungeon_id")?, faction_id: site.get("faction_id")?, archetype: site.get("archetype")?,
            tier: enumeration(&site, "tier")?, variant: enumeration(&site, "variant")?,
            allowed_ships_list: site.get("allowed_ships_list")?, denied_fitted_list: site.get("denied_fitted_list")?,
            duration_seconds: site.get("duration_seconds")?, base_lp: site.get("base_lp")?, base_vp: site.get("base_vp")?, npc_groups: sequence(&site, "npc_groups")?,
        });
    }
    definitions.sites.sort_unstable_by_key(|site| site.dungeon_id);
    for row in sequence::<Table>(&result, "distribution")? {
        definitions.distribution.push(Distribution { adjacency: enumeration(&row, "adjacency")?, tiers: tier_list(&row)?, lp_numerator: row.get("lp_numerator")?, lp_denominator: row.get("lp_denominator")?, vp_numerator: row.get("vp_numerator")?, vp_denominator: row.get("vp_denominator")? });
    }
    definitions.distribution.sort_unstable_by_key(|row| match row.adjacency { Adjacency::FL => 0, Adjacency::SL => 1, Adjacency::BL => 2 });
    validate(&definitions, version)?;
    if let Some(sde) = sde { validate_static(&definitions, sde)?; }
    Ok(definitions)
}

fn validate(definitions: &Definitions, version: &str) -> mlua::Result<()> {
    let fail = || mlua::Error::runtime("invalid FW content bounds or catalogue");
    if definitions.version != version || definitions.source_build != SOURCE_BUILD || definitions.provenance.is_empty()
        || definitions.respawn_seconds <= 0 || definitions.untouched_expiry_seconds <= 0 || definitions.scout_npc_respawn_seconds <= 0
        || definitions.vulnerability_vp <= 0 || definitions.layout.landing_distance_m <= 0
        || definitions.layout.celestial_clearance_m <= 0
        || definitions.layout.inner_offset_m <= definitions.layout.celestial_clearance_m
        || definitions.defense.minimum_numerator <= 0 || definitions.defense.minimum_denominator <= 0
        || definitions.defense.contested_numerator <= 0 || definitions.defense.contested_denominator <= 0
        || definitions.sites.is_empty() || definitions.factions.len() != 4 || definitions.distribution.len() != 3 { return Err(fail()); }
    for (index, adjacency) in [Adjacency::FL, Adjacency::SL, Adjacency::BL].into_iter().enumerate() {
        let distribution = &definitions.distribution[index];
        if distribution.adjacency != adjacency || distribution.tiers.is_empty() || distribution.lp_numerator <= 0 || distribution.lp_denominator <= 0 || distribution.vp_numerator <= 0 || distribution.vp_denominator <= 0 { return Err(fail()); }
        for (i, tier) in distribution.tiers.iter().enumerate() { if distribution.tiers[..i].contains(tier) { return Err(fail()); } }
    }
    for (index, faction) in definitions.factions.iter().enumerate() {
        if definitions.factions[..index].iter().any(|previous| previous.faction_id == faction.faction_id) || faction.npc_groups.len() != 5 { return Err(fail()); }
        for (i, group) in faction.npc_groups.iter().enumerate() {
            if group.type_ids.is_empty() || group.type_ids.windows(2).any(|ids| ids[0] >= ids[1]) || faction.npc_groups[..i].iter().any(|previous| previous.group_id == group.group_id) { return Err(fail()); }
        }
    }
    for (index, site) in definitions.sites.iter().enumerate() {
        if site.dungeon_id <= 0 || (index > 0 && definitions.sites[index - 1].dungeon_id >= site.dungeon_id)
            || site.duration_seconds <= 0 || site.base_lp < 0 || site.base_vp <= 0 || site.npc_groups.is_empty() { return Err(fail()); }
        let faction = definitions.faction(site.faction_id).ok_or_else(fail)?;
        if site.npc_groups.iter().any(|id| !faction.npc_groups.iter().any(|group| group.group_id == *id)) { return Err(fail()); }
        let open = site.tier == Tier::Open;
        if open != (site.variant == Variant::Open) || open != site.allowed_ships_list.is_none() || open != site.denied_fitted_list.is_none() { return Err(fail()); }
    }
    for faction in &definitions.factions {
        for distribution in &definitions.distribution {
            for &tier in &distribution.tiers {
                if definitions.select_site(faction.faction_id, tier, 0).is_none() || definitions.select_site(faction.faction_id, tier, 1).is_none() { return Err(fail()); }
            }
        }
    }
    Ok(())
}

fn validate_static(definitions: &Definitions, sde: &Sde) -> mlua::Result<()> {
    let fail = || mlua::Error::runtime("FW content does not match runtime SDE metadata");
    let layout = &definitions.layout;
    if sde.types.attribute(layout.gate_type, layout.gate_range_attribute).is_none_or(|range| !range.is_finite() || range <= 0.0) { return Err(fail()); }
    for faction in &definitions.factions {
        if sde.types.get(faction.ihub_type).is_none() || sde.facwar.militia_corporation(faction.faction_id).is_none()
            || sde.types.attribute(faction.capture_type, layout.capture_range_attribute).is_none_or(|range| !range.is_finite() || range < layout.landing_distance_m as f64) { return Err(fail()); }
    }
    for site in &definitions.sites {
        let dungeon = sde.dungeons.get(site.dungeon_id).ok_or_else(fail)?;
        if dungeon.archetype != Some(site.archetype) || dungeon.faction_id != Some(site.faction_id) || dungeon.gated != site.allowed_ships_list.is_some() { return Err(fail()); }
        // contains(), not allowed_groups(), must be used for runtime gate decisions.
        for id in [site.allowed_ships_list, site.denied_fitted_list].into_iter().flatten() {
            if !sde.types.iter().any(|ty| sde.typelists.contains(i64::from(id), ty.type_id, ty.group_id, ty.category_id)) { return Err(fail()); }
        }
    }
    Ok(())
}

pub(in crate::lua::content) fn retained_data(lua: &Lua, source: &[u8], authored: Vec<u8>, version: &str, config: &LuaConfig, sde: &Sde) -> mlua::Result<Vec<u8>> {
    let compiled = compile(lua, source, &authored, version, config, Some(sde), None)?;
    serde_json::to_vec(&Retained { authored, compiled }).map_err(mlua::Error::external)
}
pub(in crate::lua::content) fn rebuild(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig, sde: Option<&Sde>) -> mlua::Result<Definitions> {
    let retained: Retained = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    let compiled = compile(lua, source, &retained.authored, version, config, sde, Some(&retained.compiled))?;
    if compiled != retained.compiled { return Err(mlua::Error::runtime("retained FW content mismatch")); }
    Ok(compiled)
}
pub(crate) fn decode_retained(row: &super::super::pack::PackageData, config: &LuaConfig) -> anyhow::Result<Definitions> {
    super::super::verify_row(row, config.data_file_limit_bytes)?;
    anyhow::ensure!(row.namespace == NAMESPACE, "invalid FW retained namespace");
    let retained: Retained = serde_json::from_slice(&row.data)?;
    validate(&retained.compiled, &row.version).map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(retained.compiled)
}


/// Activation-time static references, without replacing a retained NPC roster.
pub(in crate::lua::content) fn references(definitions: &Definitions, sde: &Sde) -> mlua::Result<()> {
    validate_static(definitions, sde)?;
    for faction in &definitions.factions {
        for group in &faction.npc_groups {
            if group.type_ids.iter().any(|id| sde.types.get(*id).is_none_or(|ty| ty.group_id != Some(group.group_id) || ty.category_id != Some(CATEGORY_ENTITY))) {
                return Err(mlua::Error::runtime("retained FW NPC reference is not an entity in its frozen group"));
            }
        }
    }
    Ok(())
}