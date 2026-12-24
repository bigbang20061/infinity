//! Authenticated, retained ESS scene layout and admission policy.
//! Mirrors dynamicresources/client/ess and keeper acceleration-gate consumers.
//! The two-room layout is server-authored; activation checks resident SDE types,
//! dogma and ESS components. Historical packages retain their original terms.
use infinity_config::lua::LuaConfig;
use mlua::{Lua, Value};
use serde::{Deserialize, Serialize};

pub(crate) const NAMESPACE: &str = "ess";
pub(super) const COMPILER_IDENTITY: &str = "ess-space-v1";
/// Original scene policy: native interest isolation requires over four bubble edges.
const MIN_ROOM_SEPARATION_M: f64 = 32_000_000.0;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    pub version: String,
    pub beacon_type_id: i64,
    pub gate_type_id: i64,
    pub ess_type_id: i64,
    pub owner_id: i64,
    pub outer_offset_m: [f64; 3],
    pub gate_offset_m: f64,
    pub inner_offset_m: f64,
    pub arrival_surface_distance_m: f64,
    pub gate_denied_typelist: i64,
    pub link_allowed_typelist: i64,
    pub gate_activation_attribute: i64,
    pub field_radius_m: f64,
    pub link_range_m: f64,
    pub bubble_immunity_exempt: bool,
    pub deny_cloak: bool,
    pub deny_cyno: bool,
    pub deny_filament: bool,
    pub deny_deployables: bool,
}

pub(super) fn compile(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig) -> mlua::Result<Policy> {
    let input: serde_json::Value = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    let input = super::super::json::decode(lua, input, NAMESPACE, 0)?;
    let source = std::str::from_utf8(source).map_err(mlua::Error::external)?;
    let wrapper = format!("local input = ...; local policy = (function()\n{source}\nend)(); return policy.Compile(input)");
    let Value::Table(result) = super::policy::run_closed(lua, &wrapper, config, (input,), None)? else {
        return Err(mlua::Error::runtime("invalid ESS policy"));
    };
    for entry in result.clone().pairs::<String, Value>() {
        let (key, _) = entry?;
        if !matches!(key.as_str(), "version" | "beacon_type_id" | "gate_type_id" | "ess_type_id" | "owner_id"
            | "outer_offset_m" | "gate_offset_m" | "inner_offset_m" | "arrival_surface_distance_m"
            | "gate_denied_typelist" | "link_allowed_typelist" | "gate_activation_attribute"
            | "field_radius_m" | "link_range_m" | "bubble_immunity_exempt" | "deny_cloak"
            | "deny_cyno" | "deny_filament" | "deny_deployables") {
            return Err(mlua::Error::runtime("unknown compiled ESS policy field"));
        }
    }
    let integer = |key: &str| match result.get::<Value>(key)? {
        Value::Integer(value) => Ok(value),
        _ => Err(mlua::Error::runtime(format!("ESS policy {key} must be an integer"))),
    };
    let number = |key: &str| match result.get::<Value>(key)? {
        Value::Integer(value) => Ok(value as f64),
        Value::Number(value) => Ok(value),
        _ => Err(mlua::Error::runtime(format!("ESS policy {key} must be a number"))),
    };
    let boolean = |key: &str| match result.get::<Value>(key)? {
        Value::Boolean(value) => Ok(value),
        _ => Err(mlua::Error::runtime(format!("ESS policy {key} must be a boolean"))),
    };
    let offsets: mlua::Table = result.get("outer_offset_m")?;
    let mut outer_offset_m = [0.0; 3];
    if offsets.raw_len() != outer_offset_m.len() { return Err(mlua::Error::runtime("ESS outer offset must contain three numbers")); }
    for (axis, component) in outer_offset_m.iter_mut().enumerate() {
        *component = match offsets.get::<Value>(axis + 1)? {
            Value::Integer(value) => value as f64,
            Value::Number(value) => value,
            _ => return Err(mlua::Error::runtime("invalid ESS outer offset")),
        };
    }
    let policy = Policy {
        version: super::string(&result, "version")?,
        beacon_type_id: integer("beacon_type_id")?, gate_type_id: integer("gate_type_id")?,
        ess_type_id: integer("ess_type_id")?, owner_id: integer("owner_id")?, outer_offset_m,
        gate_offset_m: number("gate_offset_m")?, inner_offset_m: number("inner_offset_m")?,
        arrival_surface_distance_m: number("arrival_surface_distance_m")?,
        gate_denied_typelist: integer("gate_denied_typelist")?, link_allowed_typelist: integer("link_allowed_typelist")?,
        gate_activation_attribute: integer("gate_activation_attribute")?,
        field_radius_m: number("field_radius_m")?, link_range_m: number("link_range_m")?,
        bubble_immunity_exempt: boolean("bubble_immunity_exempt")?, deny_cloak: boolean("deny_cloak")?,
        deny_cyno: boolean("deny_cyno")?, deny_filament: boolean("deny_filament")?, deny_deployables: boolean("deny_deployables")?,
    };
    validate(&policy, version)?;
    Ok(policy)
}

fn validate(policy: &Policy, version: &str) -> mlua::Result<()> {
    if policy.version != version || version.is_empty() || policy.owner_id <= 0
        || [policy.beacon_type_id, policy.gate_type_id, policy.ess_type_id, policy.gate_activation_attribute]
            .iter().any(|id| i32::try_from(*id).is_err() || *id <= 0)
        || policy.gate_denied_typelist <= 0 || policy.link_allowed_typelist <= 0
        || policy.outer_offset_m.iter().any(|v| !v.is_finite())
        || [policy.gate_offset_m, policy.inner_offset_m, policy.arrival_surface_distance_m,
            policy.field_radius_m, policy.link_range_m].iter().any(|v| !v.is_finite() || *v <= 0.0)
        || policy.inner_offset_m < MIN_ROOM_SEPARATION_M
        || policy.arrival_surface_distance_m <= policy.link_range_m
        || policy.arrival_surface_distance_m >= policy.field_radius_m {
        return Err(mlua::Error::runtime("invalid ESS policy bounds or version"));
    }
    Ok(())
}

/// Check current activation references only; retained reopen never uses today's SDE.
pub(super) fn references(policy: &Policy, sde: &infinity_sde::Sde) -> mlua::Result<()> {
    let invalid = || mlua::Error::runtime("ESS policy differs from resident SDE");
    for id in [policy.beacon_type_id, policy.gate_type_id, policy.ess_type_id] {
        let id = i32::try_from(id).map_err(mlua::Error::external)?;
        if sde.types.get(id).and_then(|ty| ty.radius).is_none_or(|v| !v.is_finite() || v <= 0.0) { return Err(invalid()); }
    }
    let gate = sde.types.get(i32::try_from(policy.gate_type_id).map_err(mlua::Error::external)?).ok_or_else(invalid)?;
    if gate.attribute(i32::try_from(policy.gate_activation_attribute).map_err(mlua::Error::external)?)
        .is_none_or(|v| !v.is_finite() || v <= 0.0)
        || policy.gate_denied_typelist != infinity_sde::typelists::INVALID_SHIP_GROUPS_FOR_RANDOM_JUMP
        || policy.link_allowed_typelist != infinity_core::consts::ess::LINKABLE_TYPES_LIST {
        return Err(invalid());
    }
    let definition = sde.space_components.ess(i32::try_from(policy.ess_type_id).map_err(mlua::Error::external)?).ok_or_else(invalid)?;
    if definition.field_radius_m != policy.field_radius_m || definition.link_range_m != policy.link_range_m { return Err(invalid()); }
    Ok(())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Retained { authored: Vec<u8>, compiled: Policy }

pub(super) fn retained_data(lua: &Lua, source: &[u8], authored: Vec<u8>, version: &str, config: &LuaConfig) -> mlua::Result<Vec<u8>> {
    let compiled = compile(lua, source, &authored, version, config)?;
    serde_json::to_vec(&Retained { authored, compiled }).map_err(mlua::Error::external)
}
pub(super) fn rebuild(lua: &Lua, source: &[u8], data: &[u8], version: &str, config: &LuaConfig) -> mlua::Result<Policy> {
    let retained: Retained = serde_json::from_slice(data).map_err(mlua::Error::external)?;
    let compiled = compile(lua, source, &retained.authored, version, config)?;
    if compiled != retained.compiled { return Err(mlua::Error::runtime("retained ESS policy mismatch")); }
    Ok(compiled)
}
/// Restore authenticated mechanical terms without executing Lua.
pub(crate) fn decode_retained(row: &super::pack::PackageData, config: &LuaConfig) -> anyhow::Result<Policy> {
    super::verify_row(row, config.data_file_limit_bytes)?;
    anyhow::ensure!(row.namespace == NAMESPACE, "invalid ESS retained namespace");
    let retained: Retained = serde_json::from_slice(&row.data)?;
    validate(&retained.compiled, &row.version).map_err(|error| anyhow::anyhow!("{error}"))?;
    Ok(retained.compiled)
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
