//! ESS wire projections and the shared read-call boundary.
//! Mirrors dynamicResourceSvc.py and the ESS Agency/HUD controllers. Bank
//! balances come from the ledger; all live links come from the system actor.
use crate::client::Client;
use infinity_config::ess::{EssConfig, OUTPUT_SCALE};
use infinity_service::{call::{notify_error, Call, CallError}, identity::Identity};
use infinity_storage::dao::ess::systems::Row;
use marshal::Value;
use crate::space::ess::{Bank, Link};

/// Client dynamicresources/common/ess/const.py: inactive time window.
const INACTIVE: i64 = 0;
/// Client dynamicresources/common/ess/const.py: time to automatic payment.
const AUTOPAY_LONG: i64 = 0;
const AUTOPAY_MEDIUM: i64 = 1;
const AUTOPAY_SHORT: i64 = 2;

pub(super) fn output(ppm: i64) -> Value { Value::Float(ppm as f64 / OUTPUT_SCALE as f64) }

pub(super) fn boundary(c: &Client, call: &Call<'_>, argument_count: usize) -> Result<Identity, CallError> {
    let identity = Identity::from_session(&c.session);
    if identity.char_id <= 0 || c.login.user_id <= 0 || call.bound || call.bind_params.is_some()
        || call.args.len() != argument_count
        || !matches!(call.kwargs, Value::None | Value::Dict(_))
        || matches!(call.kwargs, Value::Dict(entries) if !entries.is_empty()) {
        return Err(notify_error(infinity_core::messages::ess::INVALID_REQUEST));
    }
    Ok(identity)
}

pub(super) fn system_argument(c: &Client, call: &Call<'_>) -> Result<i64, CallError> {
    boundary(c, call, 1)?;
    infinity_service::call::value_positive_id(call.args.first())
        .filter(|id| c.sde.map.system(*id).is_some())
        .ok_or_else(|| notify_error(infinity_core::messages::ess::INVALID_REQUEST))
}
pub(crate) fn data(row: &Row, links: &[Link]) -> Value {
    Value::dict([
        ("essID", Value::Int(row.ess_item_id)),
        ("beaconID", row.beacon_item_id.map(Value::Int).unwrap_or(Value::None)),
        ("mainValue", Value::Float(row.main_bank_isk.wire_isk())),
        ("mainBankLink", links.iter().find(|link| link.bank == Bank::Main).map(|link| Value::dict([
            ("linkID", Value::Int(link.id)), ("characterID", Value::Int(link.character)),
            ("startedAt", Value::Int(link.started)), ("completesAt", Value::Int(link.completes)),
        ])).unwrap_or_else(|| Value::Dict(vec![]))),
        ("reserveValue", Value::Float(row.reserve_bank_isk.wire_isk())),
        ("lastAutopayment", Value::Int(row.cycle_started_at)),
        ("nextScheduledAutopayment", Value::Int(row.next_autopay_at)),
        ("reserveBankPulsesTotal", Value::Int(row.reserve_pulses_total)),
        ("reserveBankPulsesRemaining", Value::Int(row.reserve_pulses_remaining)),
        ("reserveBankLastPulseInitiated", row.reserve_last_pulse_at.map(Value::Int).unwrap_or(Value::None)),
        ("reserveBankActiveLinks", Value::Int(links.iter().filter(|link| link.bank == Bank::Reserve).count() as i64)),
    ])
}

pub(super) fn agency(row: &Row) -> Value {
    Value::dict([
        ("currentOutput", output(row.dbs_output_ppm)),
        ("mainValue", Value::Float(row.main_bank_isk.wire_isk())),
        ("reserveValue", Value::Float(row.reserve_bank_isk.wire_isk())),
        ("vaultOpen", Value::Bool(row.vault_open)),
    ])
}

pub(super) fn details(row: &Row, now: i64, cfg: &EssConfig) -> Value {
    let remaining = row.next_autopay_at.saturating_sub(now).max(0) as f64
        / infinity_core::time::filetime_ticks_from_seconds(cfg.autopayment_interval_seconds) as f64;
    let state = if remaining > cfg.early_payout_threshold_factor { AUTOPAY_LONG }
        else if remaining > cfg.late_payout_threshold_factor { AUTOPAY_MEDIUM }
        else { AUTOPAY_SHORT };
    let total = row.reserve_pulses_total;
    let active = row.reserve_pulses_remaining > 0;
    let pulse = total - row.reserve_pulses_remaining + 1;
    let peak = (total as f64 / cfg.reserve_window_access_factor).round() as i64;
    let window = if !active { INACTIVE } else if pulse < peak { 1 } else if pulse == peak { 2 } else { 3 };
    Value::dict([
        ("autopaymentWindowState", Value::Int(state)),
        ("activeLinks", Value::Int(row.reserve_active_links)),
        ("totalPulses", Value::Int(if active { total } else { 0 })),
        ("reserveTimeWindowState", Value::Int(window)),
        ("reserveTimeChosen", Value::Int(if active {
            (total as f64 * cfg.reserve_pulse_interval_seconds as f64 / cfg.reserve_bank_time_access_factor).round() as i64
        } else { 0 })),
    ])
}

pub(super) fn inactive_details() -> Value { details_with_state(AUTOPAY_LONG) }

fn details_with_state(state: i64) -> Value {
    Value::dict([
        ("autopaymentWindowState", Value::Int(state)),
        ("activeLinks", Value::Int(0)),
        ("totalPulses", Value::Int(0)),
        ("reserveTimeWindowState", Value::Int(INACTIVE)),
        ("reserveTimeChosen", Value::Int(0)),
    ])
}

pub(super) fn settings(cfg: &EssConfig) -> Value {
    let diverted = cfg.main_basis_points + cfg.reserve_basis_points;
    let total = cfg.direct_basis_points + diverted;
    Value::dict([
        ("minOutput", output(cfg.min_output_ppm)),
        ("maxOutput", output(cfg.max_output_ppm)),
        ("equilibriumValue", output(cfg.equilibrium_ppm)),
        ("timeIntervalSeconds", Value::Int(cfg.time_interval_seconds)),
        ("bountiesCut", Value::Float(diverted as f64 / total as f64)),
        ("mainBankPayRatio", Value::Float(cfg.main_theft_payout_basis_points as f64 / infinity_config::ess::BASIS_POINTS as f64)),
        ("autopaymentIntervalSeconds", Value::Int(cfg.autopayment_interval_seconds)),
        ("bufferTimeSeconds", Value::Int(cfg.buffer_time_seconds)),
        ("reservePulseIntervalSeconds", Value::Int(cfg.reserve_pulse_interval_seconds)),
        ("reserveBankMaxPayout", Value::Float(cfg.reserve_bank_max_payout_isk as f64)),
        ("reserveBankTimeAccessFactor", Value::Float(cfg.reserve_bank_time_access_factor)),
        ("reserveWindowAccessFactor", Value::Float(cfg.reserve_window_access_factor)),
        ("reservePayoutExponentLead", Value::Float(cfg.reserve_payout_exponent_lead)),
        ("reservePayoutExponentTail", Value::Float(cfg.reserve_payout_exponent_tail)),
        ("reservePayoutPaddingValue", Value::Float(cfg.reserve_payout_padding_value)),
        ("earlyPayoutThresholdFactor", Value::Float(cfg.early_payout_threshold_factor)),
        ("latePayoutThresholdFactor", Value::Float(cfg.late_payout_threshold_factor)),
    ])
}
