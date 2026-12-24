//! Transient source traces with immutable admitted identities and actor deadlines.
//! Mirrors filamentSpoolup.py and the activate/decay slim contracts. Trace IDs use
//! the existing item sequence without persistent inventory rows. The runtime map
//! is not a durable lease: restart and actor loss discard traces without refund.
use std::{collections::{BTreeSet, HashMap}, sync::{Mutex, OnceLock}};
use infinity_core::{poison::lock_or_exit, time::{filetime_now, unix_ms_from_filetime_ceil}};
use crate::space::{Ball, System, MODE_RIGID};
use super::*;

/// Space-component decay lifetime for random filament traces, seconds.
const DECAY_SECONDS: i64 = 900;

pub(super) struct Record {
    pub id: i64,
    pub owner: i64,
    pub source: i64,
    pub attributes: Attributes,
    pub fleet: Option<crate::services::fleets::random_jump::Selection>,
    pub members: Arc<Vec<Member>>,
    pub position: infinity_core::vector::V3,
    pub spool_seconds: i64,
    pub ready: i64,
    pub expires: i64,
}
struct Entry { record: Arc<Record>, reserved: bool }
#[derive(Default)]
struct State { traces: HashMap<i64, Entry>, deadlines: BTreeSet<(i64, i64)> }
static STATE: OnceLock<Mutex<State>> = OnceLock::new();
fn state() -> std::sync::MutexGuard<'static, State> {
    let mut st = lock_or_exit(STATE.get_or_init(|| Mutex::new(State::default())).lock());
    // Actor unload drops its timers. Lazy deadline retirement also bounds those
    // orphaned records without a polling task or scanning all active traces.
    let now = filetime_now();
    while let Some(&(expires, id)) = st.deadlines.first() {
        if expires > now { break; }
        st.deadlines.pop_first();
        st.traces.remove(&id);
    }
    st
}

pub(super) fn deadlines(spool_seconds: i64) -> (i64, i64) {
    let now = filetime_now();
    (now + infinity_core::time::filetime_ticks_from_seconds(spool_seconds),
        now + infinity_core::time::filetime_ticks_from_seconds(DECAY_SECONDS))
}

pub(super) fn ball(sde: &infinity_sde::Sde, record: &Record, type_id: i32) -> Result<Ball, CallError> {
    let ty = sde.types.get(type_id).ok_or_else(|| CallError::Internal(anyhow::anyhow!("filament trace type missing")))?;
    let now = infinity_core::time::now_ms();
    Ok(Ball { id: record.id, type_id, owner_id: record.owner, corp_id: 0, alliance_id: 0, char_id: None,
        mode: MODE_RIGID, radius: ty.radius.ok_or_else(|| CallError::Internal(anyhow::anyhow!("filament trace radius missing")))? as f32,
        signature_radius: None, mass: ty.mass.unwrap_or(0.0), max_vel: 0.0, agility: 0.0, speed_fraction: 0.0,
        pos: record.position, vel: [0.0; 3], old_pos: record.position, old_vel: [0.0; 3], segment_acceleration: None,
        goto: [0.0; 3], follow_id: 0, follow_range: 0.0, free: false, global: false, massive: true, interactive: false,
        warp: Default::default(), last_ms: now, interpolation_anchor_ms: now, effect_stamp: 0,
        cloak: 0, cloak_until: 0, health: [1.0; 3], launcher: 0,
        slim: vec![("ownerID", Value::Int(record.owner)),
            ("activate_comp_durationSeconds", Value::Int(record.spool_seconds)),
            ("component_activate", Value::tuple([Value::Bool(false), Value::Int(record.ready)])),
            ("component_decay", Value::Int(record.expires))] })
}

/// Called only by the committed deployment's source actor publication.
pub(super) fn publish(s: &mut System, mut record: Record, mut ball: Ball) {
    (record.ready, record.expires) = deadlines(record.spool_seconds);
    for (key, value) in &mut ball.slim {
        match *key {
            "component_activate" => *value = Value::tuple([Value::Bool(false), Value::Int(record.ready)]),
            "component_decay" => *value = Value::Int(record.expires),
            _ => {}
        }
    }
    let record = Arc::new(record);
    let id = record.id;
    let ready = record.ready;
    let expires = record.expires;
    {
        let mut st = state();
        st.deadlines.insert((expires, id));
        st.traces.insert(id, Entry { record, reserved: false });
    }
    s.add_ship(ball);
    s.schedule_at(unix_ms_from_filetime_ceil(ready), move |s| {
        if state().traces.contains_key(&id) {
            s.publish_slim_field(id, "component_activate", Some(Value::tuple([Value::Bool(true), Value::Int(ready)])));
        }
    });
    s.schedule_at(unix_ms_from_filetime_ceil(expires), move |s| {
        state().traces.remove(&id);
        s.remove_ball(id);
    });
}

/// One outstanding click owns this token until the group engine publishes or
/// rolls back. Holding the token, not a mutex across awaits, excludes double use.
pub(super) struct Reservation { pub record: Arc<Record> }
impl Reservation {
    pub fn valid(&self) -> bool {
        state().traces.get(&self.record.id).is_some_and(|entry|
            entry.reserved && Arc::ptr_eq(&entry.record, &self.record))
    }
    pub fn consume(&self) {
        let mut st = state();
        if st.traces.get(&self.record.id).is_some_and(|entry| Arc::ptr_eq(&entry.record, &self.record)) {
            st.traces.remove(&self.record.id);
            st.deadlines.remove(&(self.record.expires, self.record.id));
        }
    }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(entry) = state().traces.get_mut(&self.record.id).filter(|entry| Arc::ptr_eq(&entry.record, &self.record)) {
            entry.reserved = false;
        }
    }
}
pub(super) fn reserve(id: i64, owner: i64, source: i64) -> Result<Arc<Reservation>, CallError> {
    let mut st = state();
    let entry = st.traces.get_mut(&id).ok_or_else(unavailable)?;
    if entry.record.owner != owner { return Err(failure(Code::InvalidOwner, [owner])); }
    let now = filetime_now();
    if entry.record.source != source || entry.reserved || now < entry.record.ready || now >= entry.record.expires {
        return Err(unavailable());
    }
    entry.reserved = true;
    Ok(Arc::new(Reservation { record: entry.record.clone() }))
}
