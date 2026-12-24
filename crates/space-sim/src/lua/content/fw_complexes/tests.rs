//! Authored catalogue, player-visible reward arithmetic and retained policy flows.
use super::*;
use infinity_config::lua::LuaConfig;
use mlua::Lua;

const SOURCE: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/fw_complexes/policy.lua"));
const DATA: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/lua/content/fw_complexes/data/policy.json"));

// Synthetic frozen rosters avoid a database; production always resolves startup SDE.
fn frozen_rosters() -> Definitions {
    let mut input: serde_json::Value = serde_json::from_slice(DATA).unwrap();
    input.as_object_mut().unwrap().remove("catalogue");
    input["sites"] = serde_json::json!([]);
    for faction in input["factions"].as_array_mut().unwrap() {
        let ids = faction.as_object_mut().unwrap().remove("npc_group_ids").unwrap();
        faction["npc_groups"] = ids.as_array().unwrap().iter().map(|id| serde_json::json!({"group_id":id,"type_ids":[id.as_i64().unwrap() * 10]})).collect();
    }
    serde_json::from_value(input).unwrap()
}
fn definitions() -> Definitions {
    compiler::compile(&Lua::new(), SOURCE, DATA, "1", &LuaConfig::default(), None, Some(&frozen_rosters())).unwrap()
}

#[test]
fn published_sites_rotate_through_exact_runtime_catalogue() {
    let definitions = definitions();
    let mut expected = vec![9596,9598,9599,9600,9601,9602,9603,9604,13348,13349,13350,13351,9605,9607,9609,9611,9625,9627,9629,9631,9606,9608,9610,9612,9626,9628,9630,9632,9633,9635,9637,9639,9641,9643,9645,9647,9634,9636,9638,9640,9642,9644,9646,9648,9649,9651,9652,9654,9659,9661,9662,9664,9650,9653,9660,9663,9665,9666,9667,9668];
    expected.sort_unstable();
    assert_eq!(definitions.sites.iter().map(|site| site.dungeon_id).collect::<Vec<_>>(), expected);
    for faction in &definitions.factions {
        for distribution in &definitions.distribution {
            for &tier in &distribution.tiers {
                let first = definitions.select_site(faction.faction_id, tier, 0).unwrap();
                let next = definitions.select_site(faction.faction_id, tier, 1).unwrap();
                if tier != Tier::Open { assert_eq!((first.variant, next.variant), (Variant::Navy, Variant::Advanced)); }
                else { assert_eq!(first.dungeon_id, next.dungeon_id); assert!(first.allowed_ships_list.is_none()); }
                assert_eq!(first.npc_groups.len(), if tier == Tier::Open { 2 } else { 1 });
            }
        }
    }
}

#[test]
fn capture_and_defense_use_fixed_pools_and_independent_victory_multipliers() {
    let definitions = definitions();
    let scout = definitions.site(9596).unwrap();
    let frontline = definitions.distribution(Adjacency::FL);
    let rearguard = definitions.distribution(Adjacency::BL);
    assert_eq!(definitions.lp_pool(scout, frontline, false, 0), 15000);
    assert_eq!(definitions.lp_pool(scout, frontline, true, 0), 0);
    assert_eq!(definitions.lp_pool(scout, frontline, true, 1), 1500);
    assert_eq!(definitions.lp_pool(scout, frontline, true, 75000), 11250);
    assert_eq!(definitions.lp_pool(scout, rearguard, false, 0), 100);
    assert_eq!(definitions.vp_delta(scout, rearguard, false), 125);
    assert_eq!(definitions.vp_delta(scout, frontline, true), -375);
    // Retained content, not hardcoded Rust rewards, controls the formula inputs.
    let mut authored: serde_json::Value = serde_json::from_slice(DATA).unwrap();
    authored["catalogue"][0]["base_lp"] = serde_json::json!(12000);
    let changed = compiler::compile(&Lua::new(), SOURCE, &serde_json::to_vec(&authored).unwrap(), "1", &LuaConfig::default(), None, Some(&definitions)).unwrap();
    assert_eq!(changed.lp_pool(changed.site(9596).unwrap(), frontline, false, 0), 18000);
}

#[test]
fn retained_content_keeps_its_original_rosters_and_reward_terms() {
    let definitions = definitions();
    let config = LuaConfig::default();
    let retained = serde_json::to_vec(&serde_json::json!({"authored":DATA,"compiled":definitions})).unwrap();
    let restored = rebuild(&Lua::new(), SOURCE, &retained, "1", &config, None).unwrap();
    assert_eq!(restored, definitions);
    let mut foreign: serde_json::Value = serde_json::from_slice(DATA).unwrap();
    foreign["source_build"] = serde_json::json!(3698585);
    assert!(compiler::compile(&Lua::new(), SOURCE, &serde_json::to_vec(&foreign).unwrap(), "1", &config, None, Some(&definitions)).is_err());
    let mut invalid: serde_json::Value = serde_json::from_slice(DATA).unwrap();
    invalid["distribution"][0]["lp_denominator"] = serde_json::json!(0);
    assert!(compiler::compile(&Lua::new(), SOURCE, &serde_json::to_vec(&invalid).unwrap(), "1", &config, None, Some(&definitions)).is_err());
    let mut near_rooms: serde_json::Value = serde_json::from_slice(DATA).unwrap();
    near_rooms["layout"]["inner_offset_m"] = serde_json::json!(500000);
    assert!(compiler::compile(&Lua::new(), SOURCE, &serde_json::to_vec(&near_rooms).unwrap(), "1", &config, None, Some(&definitions)).is_err());
}
