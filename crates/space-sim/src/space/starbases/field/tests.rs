//! A dormant fighter has no grant even when its cached corporation matches.
use super::*;
use crate::space::fighters::{SquadronPlacement, tests::{ball, member, prepared, squadron}};

#[test]
fn dormant_fighter_is_expelled_and_cannot_tunnel_but_warp_skips_the_segment() -> Result<()> {
    crate::tests::init_config();
    let mut s = System::new(1, Arc::default(), 1000);
    let row = Snapshot {
        item_id: 90_000_001, type_id: 12235, system_id: 1, corp_id: 1, alliance_id: None,
        position: [0.0; 3], free: false, pos_state: 4, version: 1, pos_timestamp: None,
        harmonic: 777, field_id: Some(101), field_started_ms: Some(123), password_generation: 1,
        allow_corp: true, allow_alliance: false, hp: [1.0; 3], pos_delay_ms: 0, alert_ms: None,
    };
    let id = 8;
    let stack = squadron(vec![member(0, 11, 1, 0, 1.0, 1.0, [0.0; 4])]).unwrap();
    let mut fit = crate::services::fit::Fit::for_space_type(infinity_sde::testing::types::combat_fixture(
        infinity_sde::testing::empty(crate::sde::dbuff::BINDING_BYTES, crate::tests::SUPER_WEAPON_CONTENT)), 1, Vec::new());
    fit.dogma.include_drone(id, 1, Vec::new());
    let core = prepared(stack, fit, infinity_dogma::Key::Drone(id)).unwrap();
    let admission = s.admit_squadron(id, SquadronPlacement::FreshPersistent).unwrap();
    s.add_persistent_ship(ball(id, None));
    s.install_squadron(admission, core);
    assert!(s.bind_control(id, None, None));
    s.install_starbase(row.clone(), 10.0, 1000.0, 100.0)?;
    assert!(!s.force_field_allows(id, row.item_id));
    assert!(s.balls[&id].pos[0] > 100.0);
    let cross = |s: &mut System| {
        let fighter = s.balls.get_mut(&id).unwrap();
        fighter.old_pos = [-200.0, 0.0, 0.0];
        fighter.pos = [200.0, 0.0, 0.0];
    };
    cross(&mut s);
    s.force_field_step();
    assert!(s.balls[&id].pos[0] < -100.0);
    cross(&mut s);
    s.field_warp_exit(id);
    s.force_field_step();
    assert_eq!(s.balls[&id].pos[0], 200.0);
    s.balls.get_mut(&id).unwrap().pos = [0.0; 3];
    s.field_warp_exit(id);
    s.force_field_step();
    assert!(s.inside_force_field_ball(id).is_none());
    Ok(())
}
