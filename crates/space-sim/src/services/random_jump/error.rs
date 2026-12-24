//! Random-jump refusal encoding for `randomJump/error.py` and the activation
//! controller's set-based error collection. Error arguments remain Python tuples,
//! including empty arguments, so each `(code, args)` entry is hashable. This
//! module uses no database or static data and does not choose admission policy.
use infinity_service::call::CallError;
use marshal::Value;

/// Exact `RandomJumpError` identifiers from `randomJump/error.py`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i64)]
pub(super) enum Code {
    InAbyssSystem = 1,
    InvalidKeyType = 2,
    InvalidOwner = 3,
    InvalidShipType = 4,
    ItemNotReachable = 5,
    KeyNotFound = 6,
    ProximityRestriction = 7,
    PvpTimerActive = 8,
    SafetyEngaged = 9,
    SessionChangeInProgress = 10,
    InvalidKeyAmount = 11,
    ShipInDungeon = 12,
    ShipInForceField = 13,
    ShipInWarp = 14,
    ShipIsCloaked = 15,
    ShipIsDocked = 16,
    ShipIsInvulnerable = 17,
    ShipIsSelfDestructing = 18,
    ShipIsWarpScrambled = 20,
    ShipNotFound = 21,
    ShipNotInFleet = 23,
    TooManyInFleet = 24,
    FleetMemberNotInRange = 25,
    DisableModuleBeforeJumping = 26,
    OverloadedCargo = 27,
    FleetRolesNeeded = 28,
    TriglavianSpaceOnly = 30,
    TriglavianSpaceDisallowed = 31,
    WormholeSpaceDisallowed = 34,
    InBannedSystem = 35,
    InvalidFleet = 37,
    NotActive = 38,
    ProximityToGlobalWarpDisruptor = 39,
    HighsecOnly = 40,
    CharacterSpLimit = 41,
    CharacterAgeLimit = 42,
    FleetMembersNotAgree = 100,
}

/// The catalogue takes numeric character/type IDs, counts and distances.
/// Keeping the argument vocabulary scalar prevents unhashable nested values.
pub(super) enum Argument {
    Integer(i64),
    Float(f64),
}

/// The client unpacks `for error, args in errors` and hashes the entire pair.
pub(super) fn entry(code: Code, args: impl IntoIterator<Item = Argument>) -> Value {
    Value::tuple([Value::Int(code as i64), Value::tuple(args.into_iter().map(|arg| match arg {
        Argument::Integer(value) => Value::Int(value),
        Argument::Float(value) => Value::Float(value),
    }))])
}
/// Preserve every participating pilot's refusal in one ordinary UserError.
pub(super) fn refusal(errors: Vec<Value>) -> CallError {
    CallError::User {
        msg: infinity_core::messages::MSG_RANDOM_JUMP_ERROR.into(),
        dict: vec![("errors".into(), Value::List(errors))],
    }
}

/// carbon/common/lib/const.py::UE_DATETIME, the catalogue substitution tag.
const UE_DATETIME: i64 = 14;

/// Expired event filaments use their dedicated catalogue message, not a
/// RandomJumpError wrapper. The original dogma FILETIME stays lossless.
pub(super) fn expired(type_id: i32, deadline: i64) -> CallError {
    CallError::User {
        msg: infinity_core::messages::MSG_CANT_CONSUME_EXPIRED_JUMP_FILAMENT.into(),
        dict: vec![
            ("filamentType".into(), Value::Int(i64::from(type_id))),
            ("expiryDate".into(), Value::tuple([Value::Int(UE_DATETIME), Value::Int(deadline)])),
        ],
    }
}
