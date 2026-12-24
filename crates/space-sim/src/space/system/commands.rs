//! Ordered command application at destiny boundaries.
use super::{Ball, DestinyAudience, System, Value, MILLISECONDS_PER_SECOND, MODE_WARP};

impl System {
    /// Queue a command for the next destiny boundary, retaining its enqueue stamp.
    pub fn command(&mut self, ship: i64, f: impl FnOnce(&mut Ball, i64, &System) -> Vec<Value> + Send + 'static) {
        let token = self.capture_ball(ship);
        self.actions.push_back((self.current_time, Box::new(move |s, stamp| {
            if token.is_some_and(|token| s.ball_token_current(token)) {
                let collisions = s.scene_action_collisions();
                s.apply_command(ship, stamp, collisions, f);
            }
        })));
    }

    /// Apply one stamped command inside the ordered stream. The earlier
    /// prefix's ready work settles first and the source's old published home
    /// is captured; the ball is changed, returned and its ready position
    /// refreshed, then the shared delta settles so new holders arrive only
    /// through the result-state Add. The command's own events go only to
    /// bindings that held the exact token before and still hold it.
    pub(super) fn apply_command(&mut self, ship: i64, stamp: i64, collisions: bool,
        f: impl FnOnce(&mut Ball, i64, &System) -> Vec<Value>) {
        self.settle_scene(stamp, collisions, false);
        let token = self.ball_token(ship);
        let (home, global) = token.map_or((None, false), |token| self.scene_home(token));
        let Some(mut ball) = self.balls.remove(&ship) else { return };
        ball.last_ms = self.current_time * MILLISECONDS_PER_SECOND;
        let old_warp = (ball.mode == MODE_WARP).then_some(
            (ball.effect_stamp, ball.goto, ball.warp.min_range.to_bits(), ball.warp.factor));
        let events = f(&mut ball, stamp, self);
        if old_warp.is_some_and(|old| ball.mode != MODE_WARP
            || old != (ball.effect_stamp, ball.goto, ball.warp.min_range.to_bits(), ball.warp.factor)) {
            self.cancel_warp_intent(ship);
        }
        ball.interpolation_anchor_ms = self.ms;
        ball.old_pos = ball.pos;
        ball.old_vel = ball.vel;
        ball.segment_acceleration = None;
        self.balls.insert(ship, ball);
        self.refresh_scene_location(ship);
        self.settle_scene(stamp, collisions, false);
        if !events.is_empty() {
            if let Some(token) = token {
                self.emit_destiny(DestinyAudience::Retained { token, bubble: home, global }, events);
            }
        }
    }
}
