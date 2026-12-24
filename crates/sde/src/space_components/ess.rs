//! Resident ESS field and bank-link ranges from `spacecomponentsbytype`.
//! Mirrors `spacecomponents/common/components/{essLink,appliedProximityEffects}.py`
//! and the ESS proximity sensor. Startup validates the native component shape;
//! live links, field membership and bank state remain runtime responsibilities.
use anyhow::{ensure, Context};
use serde_json::Value;
use super::{integer, number};

#[derive(Clone, Debug)]
pub struct EssDefinition {
    /// Shared `warpDisruption.warpDisruptionRange` and `appliedProximityEffects.radius`.
    pub field_radius_m: f64,
    /// `proximitySensor.detectionRange`.
    pub link_range_m: f64,
    /// `appliedProximityEffects.effects`: native dbuff collection ID and magnitude.
    pub dbuffs: Vec<(i32, f64)>,
}

pub(super) fn definition(data: &Value) -> anyhow::Result<EssDefinition> {
    for marker in ["essLink", "essBracket", "essRegistration"] {
        ensure!(data.get(marker).is_some_and(Value::is_object), "missing ESS {marker} marker");
    }
    let warp = data.get("warpDisruption").context("missing ESS warpDisruption")?;
    let proximity = data.get("proximitySensor").context("missing ESS proximitySensor")?;
    let effects = data.get("appliedProximityEffects").context("missing ESS appliedProximityEffects")?;
    let field_radius_m = number(effects, "radius")?;
    let link_range_m = number(proximity, "detectionRange")?;
    ensure!(field_radius_m.is_finite() && field_radius_m > 0.0
        && number(warp, "warpDisruptionRange")? == field_radius_m,
        "invalid or inconsistent ESS field radius");
    ensure!(link_range_m.is_finite() && link_range_m > 0.0 && link_range_m <= field_radius_m,
        "invalid ESS link range");
    ensure!(integer(effects, "delaySeconds")? == 0, "unsupported delayed ESS effects");
    ensure!(proximity.get("tags").and_then(Value::as_array).is_some_and(Vec::is_empty),
        "unsupported ESS proximity tags");
    let dbuffs = effects.get("effects").and_then(Value::as_object).context("missing ESS effects")?.iter()
        .map(|(id, value)| {
            let id = id.parse::<i32>()?;
            ensure!(id > 0, "invalid ESS dbuff ID");
            Ok((id, value.as_f64().filter(|value| value.is_finite()).context("invalid ESS dbuff magnitude")?))
        }).collect::<anyhow::Result<Vec<_>>>()?;
    ensure!(!dbuffs.is_empty(), "empty ESS effects");
    Ok(EssDefinition { field_radius_m, link_range_m, dbuffs })
}

#[cfg(test)]
mod tests;
