//! Player-facing tower scene tests for eve/client/script/parklife/playerOwned.py
//! and ui/inflight/moonmining.py. Uses committed snapshot fixtures, not live jobs.

use super::*;
pub(super) mod control;

fn unanchored() -> Snapshot {
    Snapshot {
        item_id: 90_000_001, type_id: 12235, system_id: 30_000_001,
        corp_id: 98_000_001, alliance_id: Some(99_000_001), harmonic: UNSET,
        version: 1, pos_state: 0, pos_timestamp: None, position: [30.0, 0.0, 0.0],
        allow_corp: false, allow_alliance: false, free: true,
        field_id: None, field_started_ms: None, password_generation: 0,
        alert_ms: None, hp: [1.0; 3], pos_delay_ms: 0,
    }
}

#[test]
fn anchoring_moves_the_ball_without_disclosing_access_as_ownership() -> Result<()> {
    let dropped = unanchored();
    let id = dropped.item_id;
    let mut actor = System::new(dropped.system_id, Arc::default(), 1000);
    actor.install_starbase(dropped.clone(), 10.0, 1000.0, 500.0)?;
    assert!(actor.starbase_clean(actor.ball(id).unwrap()));
    let anchored = Snapshot {
        version: 2, pos_state: 1, free: false, pos_timestamp: Some(133_000_000_000_000_000),
        position: [100_000.0, 0.0, 0.0], ..dropped.clone()
    };
    actor.install_starbase(anchored.clone(), 10.0, 1000.0, 500.0)?;
    let ball = actor.ball(id).unwrap();
    assert!(!ball.free);
    assert_eq!(ball.pos, anchored.position);
    assert_eq!(ball.corp_id, dropped.corp_id);
    let Value::Instance(_, fields) = ball.slim_item() else { panic!("missing tower slim") };
    assert_eq!(fields.get("corpID"), Some(&Value::Int(dropped.corp_id)));
    assert_eq!(fields.get("ownerID"), Some(&Value::Int(dropped.corp_id)));
    assert_eq!(fields.get("posTimestamp"), Some(&Value::Int(anchored.pos_timestamp.unwrap())));
    assert!(overlaps(ball, None, [100_015.0, 0.0, 0.0], 10.0));
    assert!(!overlaps(ball, Some(id), ball.pos, 10.0));

    let ready = Snapshot { version: 3, pos_timestamp: None, ..anchored.clone() };
    actor.install_starbase(ready.clone(), 10.0, 1000.0, 500.0)?;
    actor.apply_starbase(anchored, false)?;
    let Value::Instance(_, fields) = actor.ball(id).unwrap().slim_item() else { panic!("missing tower slim") };
    assert_eq!(fields.get("posTimestamp"), Some(&Value::None));
    let secured = Snapshot { version: 4, harmonic: 998877, allow_corp: true, pos_state: 4,
        field_id: Some(100), field_started_ms: Some(5000), ..ready };
    actor.install_starbase(secured.clone(), 10.0, 1000.0, 500.0)?;
    let ball = actor.ball(id).unwrap();
    assert_eq!(ball.corp_id, secured.corp_id);
    assert_eq!(ball.alliance_id, secured.alliance_id.unwrap());
    let ball = actor.ball(100).unwrap();
    assert_eq!(ball.alliance_id, UNSET);
    assert_eq!(ball.corp_id, secured.corp_id);
    assert!(!ball.massive && !ball.free);
    assert!(!overlaps(ball, None, secured.position, 1.0));
    assert_eq!(actor.inside_force_field(secured.position), Some(id));
    assert!(!actor.force_field_protected(id));
    assert!(actor.force_field_protected(100));
    let mut bytes = Vec::new();
    ball.write(&mut bytes, false);
    assert!(bytes.windows(std::mem::size_of::<i64>()).any(|w| w == secured.harmonic.to_le_bytes()));
    Ok(())
}

#[test]
fn scooped_tower_cannot_be_restored_by_late_delivery() -> Result<()> {
    let row = unanchored();
    let mut actor = System::new(row.system_id, Arc::default(), 1000);
    actor.install_starbase(row.clone(), 10.0, 1000.0, 500.0)?;
    actor.apply_starbase(row.clone(), true)?;
    actor.apply_starbase(row.clone(), false)?;
    assert!(!actor.contains(row.item_id));
    Ok(())
}

fn active() -> Snapshot {
    Snapshot { pos_state: 4, position: [0.0; 3], free: false, harmonic: 777,
        field_id: Some(101), field_started_ms: Some(123), ..unanchored() }
}

fn pilot(actor: &mut System, row: &Snapshot, at: V3) -> i64 {
    crate::tests::init_config();
    let mut ball = tower_ball(row, 5.0, 1000.0);
    ball.id = 200;
    ball.char_id = Some(201);
    ball.type_id = 587;
    ball.pos = at;
    ball.old_pos = at;
    ball.free = true;
    ball.slim.clear();
    actor.insert(ball);
    200
}

#[test]
fn sweep_retains_tangent_and_landing_ignores_the_travel_segment() -> Result<()> {
    let row = active();
    let mut s = System::new(row.system_id, Arc::default(), 1000);
    s.install_starbase(row.clone(), 10.0, 1000.0, 100.0)?;
    let id = pilot(&mut s, &row, [-200.0, 0.0, 0.0]);
    let b = s.balls.get_mut(&id).unwrap();
    b.pos = [200.0, 0.0, 0.0];
    b.vel = [400.0, 3.0, -1.0];
    s.force_field_step();
    assert_eq!(s.balls[&id].pos, [-106.0, 0.0, 0.0]);
    assert_eq!(s.balls[&id].vel, [-10.0, 3.0, -1.0]);
    s.balls.get_mut(&id).unwrap().pos = [200.0, 0.0, 0.0];
    s.field_warp_exit(id);
    s.force_field_step();
    assert_eq!(s.balls[&id].pos, [200.0, 0.0, 0.0]);
    assert_eq!(s.inside_force_field([100.0, 0.0, 0.0]), None);
    assert_eq!(s.inside_force_field([99.9, 0.0, 0.0]), Some(row.item_id));
    Ok(())
}

#[test]
fn switch_revocation_ejects_and_public_harmonics_do_not_grant_access() -> Result<()> {
    let mut row = active();
    row.allow_corp = true;
    let mut s = System::new(row.system_id, Arc::default(), 1000);
    s.install_starbase(row.clone(), 10.0, 1000.0, 100.0)?;
    let id = pilot(&mut s, &row, row.position);
    s.refresh_force_field(id);
    assert_eq!(s.balls[&id].harmonic(), row.harmonic);
    assert!(s.force_field_blocks(id, row.item_id));
    assert!(s.force_field_blocks(row.item_id, id));
    row.version += 1;
    row.allow_corp = false;
    s.install_starbase(row.clone(), 10.0, 1000.0, 100.0)?;
    assert_eq!(s.balls[&id].pos, [106.0, 0.0, 0.0]);
    assert_eq!(s.balls[&id].vel, [10.0, 0.0, 0.0]);
    assert_eq!(s.balls[&id].harmonic(), UNSET);
    s.balls.get_mut(&id).unwrap().slim.push(("harmonic", Value::Int(row.harmonic)));
    assert!(!s.force_field_allows(id, row.item_id));
    row.allow_alliance = true;
    row.version += 1;
    s.install_starbase(row.clone(), 10.0, 1000.0, 100.0)?;
    assert!(s.force_field_allows(id, row.item_id));
    row.version += 1;
    row.field_id = None;
    row.pos_state = 1;
    s.install_starbase(row.clone(), 10.0, 1000.0, 100.0)?;
    assert!(!s.contains(101));
    assert_eq!(s.balls[&id].harmonic(), UNSET);
    assert!(!s.force_field_allows(id, row.item_id));
    Ok(())
}

#[test]
fn independent_hardeners_stack_by_channel_and_drop_immediately() -> Result<()> {
    let row = active();
    let mut s = System::new(row.system_id, Arc::default(), 1000);
    s.install_starbase(row.clone(), 10.0, 1000.0, 100.0)?;
    for item_id in [501, 502] {
        s.starbases.facilities.insert(item_id, Facility {
            item_id, type_id: 17184, tower_id: Some(row.item_id), position: row.position,
            corp_id: row.corp_id, alliance_id: row.alliance_id, system_id: row.system_id,
            phase: "online".into(), started_ms: None, due_ms: None, generation: 1,
            version: 1, usage: [0; 3], hp: [1.0; 3],
        });
    }
    let shield = |actor: &System| {
        let mut values = [1.0; 4];
        actor.harden(row.item_id, &mut values);
        values
    };
    let both = shield(&s);
    assert!(both[2] > 0.75 * 0.75 && both[2] < 0.75);
    s.starbases.facilities.get_mut(&501).unwrap().phase = "anchored".into();
    assert_eq!(shield(&s), [1.0, 1.0, 0.75, 1.0]);
    s.starbases.facilities.get_mut(&502).unwrap().hp = [0.0; 3];
    assert_eq!(shield(&s), [1.0; 4]);
    Ok(())
}

#[test]
fn a_second_field_cannot_overlap_and_nearest_ties_prefer_the_smaller_tower() -> Result<()> {
    let first = Snapshot { allow_corp: true, ..active() };
    let mut second = Snapshot { item_id: first.item_id + 1, field_id: Some(102),
        position: [199.0, 0.0, 0.0], harmonic: 888, ..first.clone() };
    let mut s = System::new(first.system_id, Arc::default(), 1000);
    s.install_starbase(first.clone(), 10.0, 1000.0, 100.0)?;
    assert!(s.install_starbase(second.clone(), 10.0, 1000.0, 100.0).is_err());
    assert!(!s.contains(102));
    second.position[0] = 400.0;
    s.install_starbase(second.clone(), 10.0, 1000.0, 100.0)?;
    let ship = pilot(&mut s, &first, [200.0, 0.0, 0.0]);
    s.refresh_force_field(ship);
    assert_eq!(s.balls[&ship].harmonic(), first.harmonic);
    s.balls.get_mut(&ship).unwrap().pos = [201.0, 0.0, 0.0];
    s.refresh_force_field(ship);
    assert_eq!(s.balls[&ship].harmonic(), second.harmonic);
    assert!(!s.force_field_protected(ship));
    Ok(())
}

#[test]
fn password_match_is_bound_to_visible_field_generation_and_observer() -> Result<()> {
    let mut row = active();
    let mut s = System::new(row.system_id, Arc::default(), 1000);
    s.install_starbase(row.clone(), 10.0, 1000.0, 100.0)?;
    let id = pilot(&mut s, &row, [300.0, 0.0, 0.0]);
    let pilot = s.balls[&id].char_id.unwrap();
    let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
    let (done, _ready) = tokio::sync::oneshot::channel();
    assert!(s.observe(pilot, id, tx, done));
    s.tick_with_collisions(2000, false);
    let (token, session, candidates) = s.field_candidates(pilot, id).unwrap();
    assert_eq!(candidates, [(row.item_id, row.field_id.unwrap(), row.password_generation)]);
    assert!(s.apply_field_password(pilot, id, token, session, candidates.clone()));
    assert!(s.force_field_allows(id, row.item_id));
    assert!(s.apply_field_password(pilot, id, token, session, Vec::new()));
    assert!(!s.force_field_allows(id, row.item_id));
    assert!(s.apply_field_password(pilot, id, token, session, candidates.clone()));
    row.version += 1;
    row.password_generation += 1;
    s.install_starbase(row.clone(), 10.0, 1000.0, 100.0)?;
    assert!(!s.force_field_allows(id, row.item_id));
    assert!(s.apply_field_password(pilot, id, token, session, candidates.clone()));
    assert!(!s.force_field_allows(id, row.item_id));
    s.unobserve(pilot);
    assert!(!s.apply_field_password(pilot, id, token, session, candidates));
    Ok(())
}
