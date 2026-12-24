//! ESS persistence modules for system state, main-bank entitlements and audits.
//! Mirrors the dynamic resource and `dynamicresources/client/ess` consumers over
//! `game.ess_systems`, `game.ess_main_bank_contributions`, `game.ess_bank_thefts`
//! and `game.ess_autopay_history`. Runtime owners provide ACID transactions,
//! wallet credits and notifications; physical beacons and theft writes are not
//! implemented here.

pub mod systems;
pub mod contributions;
pub mod history;
