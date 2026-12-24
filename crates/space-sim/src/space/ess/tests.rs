//! Focused actor-side ESS surface-range regression; no SQL or native host.
use super::*;
use crate::space::{Pilots, tests::destiny_reference::ship};
use infinity_core::isk::IskAmount;
use std::sync::Arc;

fn row() -> Row {
    Row { solar_system_id: 1, ess_item_id: 10, beacon_item_id: Some(11), gate_item_id: Some(12), unlocker_char_id: None,
        dbs_output_ppm: 1_000_000, main_bank_isk: IskAmount::ZERO, reserve_bank_isk: IskAmount::ZERO,
        cycle_id: 1, cycle_started_at: 0, next_autopay_at: 0, dbs_period_id: 1, dbs_period_started_at: 0,
        next_dbs_at: 0, period_bounty_cents: 0, last_activity_at: 0, reserve_pulses_total: 0,
        reserve_pulses_remaining: 0, reserve_last_pulse_at: None, reserve_active_links: 0, vault_open: false, revision: 0 }
}

#[test]
fn surface_ranges_include_boundary_and_follow_sampled_movement() {
    let mut actor = System::new(1, Arc::new(Pilots::default()), 0);
    actor.ess_update(row());
    actor.ess.field_radius = 75_000.0;
    actor.ess.link_range = 10_000.0;
    let mut bank = ship(10, [0.0; 3], [0.0; 3]);
    bank.radius = 1_000.0;
    bank.free = false;
    actor.insert(bank);
    for (id, x) in [(20, 76_010.0), (21, 76_011.0), (22, 11_010.0), (23, 11_011.0)] {
        actor.insert(ship(id, [x, 0.0, 0.0], [0.0; 3]));
    }
    assert!(actor.ess_restricted(20));
    assert!(!actor.ess_restricted(21));
    assert_eq!(field::surface_gap(&actor.sampled_ball(22).unwrap(), &actor.sampled_ball(10).unwrap()), actor.ess.link_range);
    assert!(field::surface_gap(&actor.sampled_ball(23).unwrap(), &actor.sampled_ball(10).unwrap()) > actor.ess.link_range);
    assert!(!actor.ess_restricted(999));
}
