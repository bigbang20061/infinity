//! ESS scene identity, online bank links and environmental restrictions.
//! Mirrors dynamicresources/client/ess and spacecomponents ESS consumers.
//! Durable identities and balances come from game.ess_systems; links and field
//! membership are actor-local and never survive disconnect, unload or restart.
mod entities;
mod field;
pub(crate) mod links;
mod safe_logoff;
#[cfg(all(test, feature = "tests-space"))]
mod tests;

use std::collections::{BTreeMap, HashMap};
use infinity_storage::dao::ess::systems::Row;
use super::{Ball, System, MODE_RIGID};
pub(crate) use entities::{Prepared, scene_origin};
pub(crate) use links::{Bank, Link};

#[derive(Default)]
pub(crate) struct State {
    row: Option<Row>,
    gate: Option<(i64, [f64; 3], f64)>,
    field_radius: f64,
    link_range: f64,
    dbuffs: Vec<(i32, f64)>,
    links: BTreeMap<(Bank, i64), Link>,
    field_members: HashMap<i64, u64>,
    scratch: Vec<i64>,
    pending_workers: usize,
}

impl Drop for State {
    fn drop(&mut self) {
        for link in self.links.values() { link.live.store(false, std::sync::atomic::Ordering::Release); }
    }
}

impl System {
    pub(crate) fn ess_now(&self) -> i64 { self.safe_logoff_sim_time() }
    pub(crate) fn ess_row(&self) -> Option<&Row> { self.ess.row.as_ref() }
    pub(crate) fn ess_unload_blocked(&self) -> Option<&'static str> {
        if !self.ess.links.is_empty() { Some("ESS bank links are active") }
        else if self.ess.pending_workers != 0 { Some("ESS terminal business is pending") }
        else { None }
    }
    pub(crate) fn ess_beacon(&self, item: i64) -> bool {
        self.ess.row.as_ref().is_some_and(|row| row.beacon_item_id == Some(item))
    }
    pub(crate) fn ess_gate(&self, item: i64) -> Option<([f64; 3], f64)> {
        self.ess.gate.filter(|(id, _, _)| *id == item).map(|(_, point, range)| (point, range))
    }
    pub(crate) fn ess_update(&mut self, row: Row) {
        if self.ess.row.as_ref().is_some_and(|old| old.revision > row.revision) { return; }
        let locked = row.reserve_pulses_remaining == 0;
        self.ess.row = Some(row);
        if locked {
            let characters: Vec<_> = self.ess.links.values().filter(|l| l.bank == Bank::Reserve).map(|l| l.character).collect();
            for character in characters { self.ess_unlink(character, Bank::Reserve, links::REASON_LEFT); }
        }
    }
    pub(crate) fn ess_restorable(&self, ball: &Ball) -> bool {
        ball.mode == MODE_RIGID && self.ess.row.as_ref().is_some_and(|row|
            std::iter::once(row.ess_item_id).chain(row.beacon_item_id).chain(row.gate_item_id).any(|id| id == ball.id))
    }
    pub(crate) fn ess_tick(&mut self) {
        if self.ess.row.is_none() { return; }
        self.ess_sample_field();
        self.ess_check_links();
    }
    /// Session/warp/cloak/destruction adapters call this before changing membership.
    pub(crate) fn ess_departure(&mut self, ship: i64) {
        if self.structure_access_held(ship) { return; }
        let links: Vec<_> = self.ess.links.values().filter(|l| l.ship == ship).map(|l| (l.character, l.bank)).collect();
        for (character, bank) in links { self.ess_unlink(character, bank, links::REASON_LEFT); }
        self.ess_remove_field(ship);
    }
    pub(crate) fn ess_clear_links(&mut self) {
        while let Some((&(bank, character), _)) = self.ess.links.first_key_value() {
            self.ess_unlink(character, bank, links::REASON_LEFT);
        }
    }
}
