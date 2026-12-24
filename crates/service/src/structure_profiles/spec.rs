//! structures/settings.py: admission, percentage points and integral ISK/LO.
//! Decode the shortest round-trip wire decimal without rounding extra digits.
use crate::call::{CallError, notify_error};
use infinity_core::messages::structures::INVALID_SETTING;

pub const DOCK: i64 = 19;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SettingValue {
    PercentBasisPoints(i64),
    WholeUnits(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Denied,
    Allowed { value: Option<SettingValue> },
}

impl SettingValue {
    pub fn to_wire(self) -> f64 {
        match self {
            Self::PercentBasisPoints(n) => n as f64 / 100.0,
            Self::WholeUnits(n) => n as f64,
        }
    }

    pub fn to_storage(self) -> String {
        match self {
            Self::PercentBasisPoints(n) => format!("{}.{:02}", n / 100, n % 100),
            Self::WholeUnits(n) => n.to_string(),
        }
    }
}

fn admission(id: i64) -> bool { matches!(id, 17 | DOCK | 35 | 36) }

pub fn from_wire(id: i64, value: f64) -> Result<Option<SettingValue>, CallError> {
    if !value.is_finite() || value < 0.0 { return Err(notify_error(INVALID_SETTING)); }
    if value == 0.0 { return from_storage(id, (!admission(id)).then_some("0")); }
    from_storage(id, Some(&value.to_string()))
}

pub fn from_storage(id: i64, value: Option<&str>) -> Result<Option<SettingValue>, CallError> {
    let invalid = || notify_error(INVALID_SETTING);
    let Some(text) = value else { return admission(id).then_some(None).ok_or_else(invalid); };
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    let fraction = fraction.trim_end_matches('0');
    if !whole.bytes().all(|b| b.is_ascii_digit()) || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return Err(invalid());
    }
    let n = whole.parse::<i64>().map_err(|_| invalid())?;
    let result = match id {
        3 | 4 | 26..=33 => {
            let (limit, digits) = match id { 3 => (5000, 1), 4 => (1150, 1), _ => (1000, 2) };
            if n > limit / 100 || fraction.len() > digits { return Err(invalid()); }
            let mut bytes = fraction.bytes().map(|b| i64::from(b - b'0'));
            let points = n * 100 + bytes.next().unwrap_or_default() * 10 + bytes.next().unwrap_or_default();
            if points > limit { return Err(invalid()); }
            SettingValue::PercentBasisPoints(points)
        }
        20 | 23 | 34 => {
            let limit = match id { 20 => 1_000_000_000, 23 => 100_000_000, _ => 2000 };
            if n > limit || !fraction.is_empty() { return Err(invalid()); }
            SettingValue::WholeUnits(n)
        }
        _ => return Err(invalid()),
    };
    Ok(Some(result))
}
