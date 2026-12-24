//! Operator policy for durable militia organization transitions.
//! Mirrors no client settings; no database data is read here.
//! Capture progression and rewards are not configured by this module.
use serde::Deserialize;
use infinity_core::consts::FILETIME_SECOND;

#[derive(Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FacwarConfig {
    /// Server policy: organization joining and leaving take one day.
    pub transition_seconds: i64,
    /// Server policy: every member must meet this raw faction standing floor.
    pub minimum_member_standing: f64,
}
impl Default for FacwarConfig {
    fn default() -> Self { Self { transition_seconds: 86400, minimum_member_standing: -5.0 } }
}
impl FacwarConfig {
    pub(crate) fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(self.transition_seconds > 0, "facwar.transition_seconds must be positive");
        crate::game::duration("facwar.transition_seconds", self.transition_seconds, FILETIME_SECOND, true)?;
        anyhow::ensure!(self.minimum_member_standing.is_finite() && (-10.0..=10.0).contains(&self.minimum_member_standing), "facwar.minimum_member_standing must be between -10 and 10");
        Ok(())
    }
}
#[cfg(test)] mod tests;
