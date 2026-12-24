//! Bank-link admission, interruption and simulation-clock main completion.
//! Mirrors ESS main/reserve link notifications. Actor state is authoritative
//! for live membership; terminal business runs on the existing deferred worker.
use std::{future::Future, sync::{Arc, atomic::{AtomicBool, Ordering}}};
use infinity_core::{consts::ess::LINKABLE_TYPES_LIST, time::filetime_ticks_from_seconds};
use crate::space::{System, combat::CombatPhase};

/// dynamicresources/common/ess disconnect reason: explicit unlink.
pub(crate) const REASON_MANUAL: i64 = 0;
/// dynamicresources/common/ess disconnect reason: out of link range.
pub(crate) const REASON_DISTANCE: i64 = 1;
/// dynamicresources/common/ess disconnect reason: departed/ineligible hull.
pub(crate) const REASON_LEFT: i64 = 2;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Bank { Main, Reserve }

#[derive(Clone)]
pub(crate) struct Link {
    pub(crate) id: i64,
    pub(crate) system: i64,
    pub(crate) character: i64,
    pub(crate) ship: i64,
    pub(crate) membership: u64,
    pub(crate) started: i64,
    pub(crate) completes: i64,
    pub(crate) bank: Bank,
    pub(crate) live: Arc<AtomicBool>,
    pub(crate) pending: bool,
}

impl System {
    fn ess_active_hull(&self, character: i64, ship: i64) -> bool {
        let Some(row) = self.ess.row.as_ref() else { return false; };
        let Some(ball) = self.sampled_ball(ship) else { return false; };
        ball.char_id == Some(character) && self.pilot_ball(character).is_some_and(|b| b.id == ship)
            && self.pilot_binding(character).is_some()
            && self.same_bubble(ship, row.ess_item_id) && ball.cloak == 0 && ball.mode != crate::space::MODE_WARP
            && self.combat_phase(ship) == Some(CombatPhase::Live)
    }
    fn ess_ship_admitted(&self, character: i64, ship: i64) -> bool {
        let Some(ball) = self.ball(ship) else { return false; };
        let Some(sde) = self.sde() else { return false; };
        let Some(ty) = sde.types.get(ball.type_id) else { return false; };
        self.ess_active_hull(character, ship)
            && sde.typelists.contains(LINKABLE_TYPES_LIST, ball.type_id, ty.group_id, ty.category_id)
    }
    pub(crate) fn ess_unlock_admission(&self, character: i64, ship: i64) -> bool {
        self.ess_active_hull(character, ship) && self.ess_in_link_range(ship)
            && self.ball(ship).and_then(|b| self.sde()?.types.get(b.type_id))
                .and_then(|ty| ty.group_id).is_some_and(|group| group != infinity_core::consts::GROUP_CAPSULE)
    }
    fn ess_in_link_range(&self, ship: i64) -> bool {
        let Some(row) = self.ess.row.as_ref() else { return false; };
        self.sampled_ball(ship).zip(self.sampled_ball(row.ess_item_id)).is_some_and(|(ship, ess)|
            super::field::surface_gap(&ship, &ess) <= self.ess.link_range)
    }
    /// Capture one current hull generation and the same FILETIME the logoff HUD uses.
    /// Business callers perform monetary/window admission before installing it.
    fn ess_link_slot_available(&self, character: i64, bank: Bank) -> bool {
        !self.ess.links.values().any(|link| link.character == character)
            && (bank != Bank::Main || !self.ess.links.values().any(|link| link.bank == Bank::Main))
    }
    fn ess_can_link(&self, character: i64, ship: i64, bank: Bank) -> bool {
        self.ess_ship_admitted(character, ship) && self.ess_in_link_range(ship)
            && self.ess_link_slot_available(character, bank)
            && (bank != Bank::Reserve || self.ess.row.as_ref().is_some_and(|row| row.reserve_pulses_remaining > 0))
    }
    pub(crate) fn ess_link_admission(&self, character: i64, ship: i64, bank: Bank) -> Option<Link> {
        if !self.ess_can_link(character, ship, bank) { return None; }
        let started = self.ess_now();
        let completes = if bank == Bank::Main {
            started + filetime_ticks_from_seconds(infinity_config::game().ess.buffer_time_seconds)
        } else { 0 };
        Some(Link { id: i64::try_from(crate::space::targeting::next_generation()).ok()?, system: self.system_id(),
            character, ship, membership: self.combat_membership_generation(ship)?,
            started, completes, bank, live: Arc::new(AtomicBool::new(true)), pending: false })
    }
    pub(crate) fn ess_install_link(&mut self, link: Link) -> bool {
        // The business guard retains the admission sampled before COMMIT;
        // coasting cannot turn a committed link into a post-commit refusal.
        if link.system != self.system_id() || !link.live.load(Ordering::Acquire)
            || !self.ess_link_slot_available(link.character, link.bank)
            || (!self.structure_access_held(link.ship) && !self.ess_can_link(link.character, link.ship, link.bank))
            || self.combat_membership_generation(link.ship) != Some(link.membership) { return false; }
        self.ess.links.insert((link.bank, link.character), link);
        true
    }
    fn ess_valid_link(&self, link: &Link) -> bool {
        link.live.load(Ordering::Acquire) && self.combat_membership_generation(link.ship) == Some(link.membership)
            && self.ess_ship_admitted(link.character, link.ship) && self.ess_in_link_range(link.ship)
    }
    pub(crate) fn ess_link(&self, id: i64) -> Option<Link> {
        self.ess.links.values().find(|link| link.id == id && self.ess_valid_link(link)).cloned()
    }
    /// Reserve pulse recipients are frozen in character-ID order, never arrival order.
    pub(crate) fn ess_links(&self, bank: Bank) -> Vec<Link> {
        self.ess.links.values().filter(|link| link.bank == bank && self.ess_valid_link(link)).cloned().collect()
    }
    /// Terminal business has already selected and notified the outcome.
    pub(crate) fn ess_finish_link(&mut self, id: i64) -> bool {
        let Some(key) = self.ess.links.iter().find_map(|(key, link)| (link.id == id).then_some(*key)) else { return false; };
        if let Some(link) = self.ess.links.remove(&key) { link.live.store(false, Ordering::Release); }
        true
    }
    pub(crate) fn ess_unlink(&mut self, character: i64, bank: Bank, reason: i64) {
        let Some(link) = self.ess.links.remove(&(bank, character)) else { return; };
        link.live.store(false, Ordering::Release);
        if let Some((world, row)) = self.combat_world().zip(self.ess.row.clone()) {
            self.ess_defer(world.clone(), crate::services::ess::notifications::disconnect(world, row, link, reason));
        }
    }
    pub(super) fn ess_check_links(&mut self) {
        let mut pending = Vec::new();
        for link in self.ess.links.values() {
            if self.structure_access_held(link.ship) { continue; }
            if !self.ess_valid_link(link) {
                let reason = if self.ess_ship_admitted(link.character, link.ship) { REASON_DISTANCE } else { REASON_LEFT };
                pending.push((link.character, link.bank, reason));
            }
        }
        for (character, bank, reason) in pending { self.ess_unlink(character, bank, reason); }
        let due = self.ess.links.values().find(|link| link.bank == Bank::Main && !link.pending
            && !self.structure_access_held(link.ship) && self.ess_now() >= link.completes).cloned();
        if let Some(link) = due {
            if let Some(world) = self.combat_world() {
                if let Some(current) = self.ess.links.get_mut(&(link.bank, link.character)) { current.pending = true; }
                self.ess_defer(world.clone(), crate::services::ess::main_bank::complete(world, link));
            }
        }
    }
    fn ess_defer(&mut self, world: Arc<crate::space::World>, job: impl Future<Output = ()> + Send + 'static) {
        self.ess.pending_workers += 1;
        let system = self.system_id();
        let incarnation = self.actor_incarnation();
        self.defer(async move {
            job.await;
            world.post(system, move |s| {
                if s.actor_incarnation() == incarnation { s.ess.pending_workers -= 1; }
            });
        });
    }
}
