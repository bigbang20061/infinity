//! Resident filament dogma values for `randomJumpController.py` and
//! `randomJumpSvc.py`. Attribute names and units come from `dogma/const.py` and
//! the SDE dogma attribute/unit records. No static SQL, destination-pool
//! inference, fleet policy or lifecycle/payment policy is implemented here.
use infinity_sde::types::TypeData;

use infinity_core::consts::random_jump::*;

/// Explicit per-type attributes, without substituting another family's values.
/// In particular, an absent PvP timeout does not become a 900-second timeout,
/// and an absent distance limit does not become the dogma definition's default.
#[derive(Clone, Debug)]
pub(super) struct Attributes {
    pub radius_m: f64,
    pub max_ships: i64,
    pub active_system: bool,
    pub location_list: Option<i64>,
    pub distance_max_ly: Option<f64>,
    pub last_jump: Option<i64>,
    pub minimal_jumps: Option<i64>,
    pub pvp_seconds: Option<i64>,
    pub spool_seconds: Option<i64>,
    pub highsec_only: bool,
    pub sp_limit: Option<i64>,
    pub age_limit_ticks: Option<i64>,
}

impl Attributes {
    /// Malformed resident data is a static-data error, not a player refusal.
    pub(super) fn read(ty: &TypeData) -> anyhow::Result<Self> {
        let radius_m = number(ty, ATTR_RADIUS)?.ok_or_else(|| anyhow::anyhow!("filament radius missing"))?;
        let max_ships = integer(ty, ATTR_MAX_SHIPS)?.ok_or_else(|| anyhow::anyhow!("filament capacity missing"))?;
        anyhow::ensure!(radius_m > 0.0 && max_ships > 0, "invalid filament radius or capacity");
        let last_jump = match number(ty, ATTR_LAST_JUMP)? {
            Some(days) if days != 0.0 => Some(infinity_core::time::filetime_from_dogma_days(days)
                .ok_or_else(|| anyhow::anyhow!("invalid filament expiry datetime"))?),
            _ => None,
        };
        let age_limit_ticks = number(ty, ATTR_AGE_LIMIT)?.map(|hours| {
            infinity_core::time::filetime_ticks_from_hours(hours)
                .ok_or_else(|| anyhow::anyhow!("invalid filament age limit"))
        }).transpose()?;
        Ok(Self {
            radius_m,
            max_ships,
            active_system: boolean(ty, ATTR_ACTIVE_SYSTEM)?,
            location_list: integer(ty, ATTR_LOCATION_LIST)?,
            distance_max_ly: number(ty, ATTR_DISTANCE_MAX)?,
            last_jump,
            minimal_jumps: integer(ty, ATTR_MINIMAL_JUMPS)?,
            pvp_seconds: integer(ty, ATTR_PVP_SECONDS)?,
            spool_seconds: integer(ty, ATTR_SPOOL_SECONDS)?,
            highsec_only: boolean(ty, ATTR_HIGHSEC_ONLY)?,
            sp_limit: integer(ty, ATTR_SP_LIMIT)?,
            age_limit_ticks,
        })
    }

    /// `randomJumpSvc.py::_IsEventActive` uses a strict wall-clock comparison.
    pub(super) fn expired(&self, now: i64) -> bool {
        self.last_jump.is_some_and(|expiry| expiry < now)
    }
}

fn number(ty: &TypeData, attribute: i32) -> anyhow::Result<Option<f64>> {
    let value = ty.attribute(attribute);
    anyhow::ensure!(value.is_none_or(|v| v.is_finite() && v >= 0.0), "invalid filament attribute {attribute}");
    Ok(value)
}

fn integer(ty: &TypeData, attribute: i32) -> anyhow::Result<Option<i64>> {
    number(ty, attribute)?.map(|value| {
        anyhow::ensure!(value.fract() == 0.0 && value < i64::MAX as f64, "invalid integer filament attribute {attribute}");
        Ok(value as i64)
    }).transpose()
}

fn boolean(ty: &TypeData, attribute: i32) -> anyhow::Result<bool> {
    let value = integer(ty, attribute)?.unwrap_or(0);
    anyhow::ensure!(value == 0 || value == 1, "invalid boolean filament attribute {attribute}");
    Ok(value == 1)
}
