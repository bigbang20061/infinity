//! Operator policy for safe logoff and ordinary-space connection-loss retention.
//! Mirrors the safeLogoffTimer.py simulation countdown; abrupt retention uses
//! wall-clock combat deadlines. Neither process-local timer survives restart.

use anyhow::Result;
use serde::Deserialize;

#[derive(Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SafeLogoffConfig {
    /// Server countdown policy in simulation seconds; default 30.
    pub countdown_seconds: i64,
    /// Server ordinary-space disconnect retention policy in wall seconds; default 60.
    pub abrupt_disconnect_seconds: i64,
}

impl Default for SafeLogoffConfig {
    fn default() -> Self { Self { countdown_seconds: 30, abrupt_disconnect_seconds: 60 } }
}

impl SafeLogoffConfig {
    pub(super) fn validate(&self) -> Result<()> {
        anyhow::ensure!(self.countdown_seconds > 0, "safe_logoff.countdown_seconds must be positive");
        super::duration("safe_logoff.countdown_seconds", self.countdown_seconds,
            infinity_core::consts::FILETIME_SECOND, true)?;
        anyhow::ensure!(self.abrupt_disconnect_seconds > 0, "safe_logoff.abrupt_disconnect_seconds must be positive");
        super::duration("safe_logoff.abrupt_disconnect_seconds", self.abrupt_disconnect_seconds,
            infinity_core::consts::FILETIME_SECOND, true)
    }
}
