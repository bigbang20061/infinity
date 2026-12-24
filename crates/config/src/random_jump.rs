//! Operator policy for random-jump filaments, read from the root random_jump section.
//! This server policy mirrors no client configuration and uses no database tables.
//! Ship eligibility and spool-up timings remain client/SDE rules, not settings here.

use serde::Deserialize;

#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RandomJumpConfig {
    /// Server policy: optionally refuse filament travel while safety is green.
    pub block_safety_green: bool,
}
