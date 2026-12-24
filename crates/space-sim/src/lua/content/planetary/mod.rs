//! Immutable server-authored PI model. A change to either input requires a new
//! version: pressure histories and installed quantities outlive Lua reloads.

use std::sync::OnceLock;

use mlua::{Error, Lua, Table};
use serde::Deserialize;

pub(crate) const NAMESPACE: &str = "planetary";
pub(crate) const VERSION: &str = "planetary-v1";
pub(crate) const BANDS: usize = 30;
const SOURCE: &[u8] = include_bytes!("../../../../lua/content/planetary/policy.lua");
const DATA: &[u8] = include_bytes!("../../../../lua/content/planetary/data/policy.json");

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Policy {
    bands: usize,
    pub(crate) mean: [f64; 2],
    pub(crate) hotspots: usize,
    pub(crate) width: [f64; 2],
    pub(crate) radial_samples: usize,
    pub(crate) pressure_rings: usize,
    pub(crate) pressure_cutoff_sigma: f64,
    pub(crate) pressure_per_day: f64,
    pub(crate) half_life_hours: f64,
    pub(crate) max_pressure: f64,
    #[serde(skip)]
    pub(crate) seed_domain: String,
}

pub(crate) fn compile(source: &[u8], data: &[u8], version: &str) -> mlua::Result<&'static Policy> {
    if version != VERSION || source != SOURCE || data != DATA {
        return Err(Error::runtime("planetary package identity mismatch"));
    }
    static POLICY: OnceLock<Policy> = OnceLock::new();
    if let Some(policy) = POLICY.get() {
        return Ok(policy);
    }
    let lua = Lua::new();
    let spec: Table = lua.load(source).set_environment(lua.create_table()?).eval()?;
    let mut p: Policy = serde_json::from_slice(data).map_err(Error::external)?;
    p.seed_domain = spec.get("seed_domain")?;
    if spec.get::<String>("key")? != NAMESPACE
        || spec.get::<i32>("schema_version")? != 1
        || spec.get::<String>("content_version")? != version
        || spec.get::<String>("model")? != "gaussian-sh-linear-recovery"
        || p.seed_domain != version || p.bands != BANDS
        || p.mean != [40.0, 120.0] || p.hotspots != 8 || p.width != [0.12, 0.40]
        || p.radial_samples != 512 || p.pressure_rings != 256 || p.pressure_cutoff_sigma != 9.0
        || p.pressure_per_day != 0.08 || p.half_life_hours != 48.0 || p.max_pressure != 0.80
    {
        return Err(Error::runtime("invalid planetary v1 policy"));
    }
    Ok(POLICY.get_or_init(|| p))
}

pub(crate) fn policy() -> mlua::Result<&'static Policy> {
    compile(SOURCE, DATA, VERSION)
}

#[cfg(all(test, feature = "tests-lua"))]
mod tests;
