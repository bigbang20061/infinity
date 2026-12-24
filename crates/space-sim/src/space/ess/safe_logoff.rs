//! Shared safe-logoff conditions for online links and reserve unlockers.
//! Mirrors safeLogoffTimer.py localization labels. Current links live in this
//! actor; the persistent reserve-window owner index follows characters across
//! ships and solar systems. All three shared logoff gates call this function.
use crate::space::System;
use infinity_core::messages::safe_logoff as labels;

impl System {
    pub(crate) fn ess_safe_logoff_conditions(&self, character: i64, _ship: i64) -> Vec<&'static str> {
        let mut failed = Vec::new();
        if self.ess.links.values().any(|link| link.character == character && link.live.load(std::sync::atomic::Ordering::Acquire)) {
            failed.push(labels::CONDITION_LINKED_TO_ESS);
        }
        if crate::services::ess::reserve::unlocked_by(character) {
            failed.push(labels::CONDITION_UNLOCKED_RESERVE_BANK);
        }
        failed
    }
}
