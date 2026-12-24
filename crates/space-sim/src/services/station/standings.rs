//! Shared station service standing admission for evestations/standingsrestriction.py.
//! Uses startup SDE restrictions and raw character/corporation standings. The SDE
//! loader only admits skill-exempt restriction owners, so raw equals effective.
//! Pirate-militia facility rules remain in their owning clone policy.
use infinity_core::messages;
use infinity_service::call::{db_err, user_error, CallError};
use infinity_storage::Executor;
use infinity_sde::Sde;
use marshal::Value;
/// Decimal precision used by evestations/standingsrestriction.py.
const STANDING_SCALE: u128 = 100;
/// IEEE 754 binary64 fraction width and exponent bias.
const F64_FRACTION_BITS: u32 = 52;
const F64_EXPONENT_BIAS: i32 = 1023;
const F64_EXPONENT_MASK: u64 = 0x7ff;

fn rounded_standing(value: f64) -> f64 {
    if !value.is_finite() || value == 0.0 { return value; }
    let bits = value.abs().to_bits();
    let exponent = ((bits >> F64_FRACTION_BITS) & F64_EXPONENT_MASK) as i32;
    let fraction = bits & ((1_u64 << F64_FRACTION_BITS) - 1);
    let (mantissa, power) = if exponent == 0 {
        (fraction, 1 - F64_EXPONENT_BIAS - F64_FRACTION_BITS as i32)
    } else {
        (fraction | (1_u64 << F64_FRACTION_BITS), exponent - F64_EXPONENT_BIAS - F64_FRACTION_BITS as i32)
    };
    if power >= 0 { return value; }
    let shift = (-power) as u32;
    let scaled = u128::from(mantissa) * STANDING_SCALE;
    let rounded = if shift >= u128::BITS {
        0
    } else {
        let quotient = scaled >> shift;
        let remainder = scaled & ((1_u128 << shift) - 1);
        quotient + u128::from(remainder >= (1_u128 << (shift - 1)))
    };
    ((rounded as f64) / STANDING_SCALE as f64).copysign(value)
}

/// appConst.stationServiceOfficeRental: compares the corporation, not its member.
pub(super) const OFFICE_RENTAL: i32 = 23;

pub(crate) async fn check(ex: &(impl Executor + ?Sized), sde: &Sde, to: i64, station: &infinity_sde::map::Station, service: i32, corporation: Option<&infinity_social::standings::policy::Policy>) -> Result<(), CallError> {
    let faction = station.solar_system_id.and_then(|id| sde.map.system(id)).and_then(|system| system.faction_id);
    let restrictions = [station.owner_id, faction].map(|from| {
        from.and_then(|from| sde.map.required_station_standing(from, service).map(|required| (from, required)))
    });
    if restrictions.iter().all(Option::is_none) { return Ok(()); }
    let corporate = match corporation {
        Some(policy) => Some(infinity_social::standings::corporation::values(ex, sde, to, policy, infinity_core::time::filetime_now()).await?),
        None => None,
    };
    for (from, required) in restrictions.into_iter().flatten() {
        let current = match &corporate {
            Some(values) => values.get(&from).copied().unwrap_or(0.0),
            None => infinity_service::standings::standing(ex, to, from).await?,
        };
        if !current.is_finite() || !required.is_finite() { return Err(db_err(anyhow::anyhow!("invalid station standing"))); }
        let current = rounded_standing(current);
        let required = rounded_standing(required);
        if current < required {
            let message = if corporate.is_some() { messages::clones::MSG_STANDINGS_RESTRICTION_CORPORATION_GENERIC } else { messages::clones::MSG_STANDINGS_RESTRICTION_GENERIC };
            return Err(user_error(message, vec![("from_id".into(), Value::Int(from)), ("to_id".into(), Value::Int(to)), ("current_standing".into(), Value::Float(current)), ("required_standing".into(), Value::Float(required))]));
        }
    }
    Ok(())
}

#[cfg(all(test, feature = "tests-services"))] mod tests;
