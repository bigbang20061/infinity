//! ESS package round-trip and mechanical admission bounds.
use super::*;

#[test]
fn retained_scene_keeps_its_compiled_layout_without_lua() {
    let lua = Lua::new();
    let config = LuaConfig::default();
    let source = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/ess/policy.lua"));
    let data = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/ess/data/policy.json"));
    let compiled = compile(&lua, source, data, "1", &config).unwrap();
    let frozen = retained_data(&lua, source, data.to_vec(), "1", &config).unwrap();
    assert_eq!(rebuild(&lua, source, &frozen, "1", &config).unwrap(), compiled);
    let row = super::super::package_row(NAMESPACE.into(), "1".into(), Vec::new(), source.to_vec(), frozen).unwrap();
    drop(lua);
    assert_eq!(decode_retained(&row, &config).unwrap(), compiled);
}

#[test]
fn scene_rejects_unsafe_geometry_and_retained_mismatch() {
    let lua = Lua::new();
    let config = LuaConfig::default();
    let source = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/ess/policy.lua"));
    let data = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/ess/data/policy.json"));
    let mut invalid: serde_json::Value = serde_json::from_slice(data).unwrap();
    invalid["arrival_surface_distance_m"] = invalid["link_range_m"].clone();
    assert!(compile(&lua, source, &serde_json::to_vec(&invalid).unwrap(), "1", &config).is_err());
    let mut invalid: serde_json::Value = serde_json::from_slice(data).unwrap();
    invalid["inner_offset_m"] = serde_json::json!(MIN_ROOM_SEPARATION_M - 1.0);
    assert!(compile(&lua, source, &serde_json::to_vec(&invalid).unwrap(), "1", &config).is_err());
    let frozen = retained_data(&lua, source, data.to_vec(), "1", &config).unwrap();
    let mut retained: serde_json::Value = serde_json::from_slice(&frozen).unwrap();
    retained["compiled"]["gate_offset_m"] = serde_json::json!(1);
    assert!(rebuild(&lua, source, &serde_json::to_vec(&retained).unwrap(), "1", &config).is_err());
}
