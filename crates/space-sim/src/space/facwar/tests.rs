//! Capture-clock player scenarios: outnumbering never accelerates, an enemy
//! arrival pauses, departure holds progress, and defenders must erase offense.
use super::*;

#[test]
fn militia_presence_pauses_holds_and_reverses_one_capture_clock() {
    let minute = infinity_core::time::seconds_to_ms(60.0) as i64;
    let duration = minute * 10;
    let mut progress = advance(0, duration, minute, true, false, false);
    assert_eq!(progress, 0, "uncleared defenders block offense");
    progress = advance(progress, duration, minute, true, false, true);
    assert_eq!(progress, minute);
    progress = advance(progress, duration, minute, true, true, true);
    assert_eq!(progress, minute, "both militias contest instead of racing");
    progress = advance(progress, duration, minute, false, false, true);
    assert_eq!(progress, minute, "empty sites hold earned progress");
    progress = advance(progress, duration, minute, false, true, false);
    assert_eq!(progress, 0, "defense does not require killing friendly NPCs");
    progress = advance(progress, duration, duration, false, true, false);
    assert_eq!(progress, -duration);
    assert_eq!(advance(0, duration, duration, true, false, true), duration);
}
