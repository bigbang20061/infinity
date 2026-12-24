//! Shared random-jump regions, dogma attribute IDs and distance units.
//! Region and attribute identities come from client idCheckers.py and dogma/const.py
//! and the SDE; destination pools and gameplay policy are not defined here.

/// SDE region Pochven.
pub const REGION_POCHVEN: i64 = 10000070;
/// SDE region Exordium.
pub const REGION_EXORDIUM: i64 = 10001004;
/// Client `idCheckers.py::IsJoveSystem` region IDs.
pub const JOVE_REGIONS: [i64; 3] = [10000017, 10000019, 10000004];
/// IAU light year in metres, used by server static map coordinates and jump drives.
pub const METERS_PER_LIGHT_YEAR: f64 = 9_460_730_472_580_800.0;

/// `dogma/const.py::attributeMicroJumpPortalRadius`, metres.
pub const ATTR_RADIUS: i32 = 2067;
/// `dogma/const.py::attributeMicroJumpPortalMaxShipCandidates`, ship count.
pub const ATTR_MAX_SHIPS: i32 = 2832;
/// `dogma/const.py::attributeActiveSystemJump`, boolean.
pub const ATTR_ACTIVE_SYSTEM: i32 = 3025;
/// `dogma/const.py::attributeLocationListID`, location-list reference.
pub const ATTR_LOCATION_LIST: i32 = 3096;
/// `dogma/const.py::attributeLightYearDistanceMax`, light years.
pub const ATTR_DISTANCE_MAX: i32 = 3097;
/// `dogma/const.py::attributeFilamentLastJumpDateTime`, SDE datetime.
pub const ATTR_LAST_JUMP: i32 = 3207;
/// `dogma/const.py::attributeFilamentMinimalJumps`, gate-jump count.
pub const ATTR_MINIMAL_JUMPS: i32 = 5671;
/// `dogma/const.py::attributePvpTimerTimeoutSeconds`, seconds.
pub const ATTR_PVP_SECONDS: i32 = 5672;
/// `dogma/const.py::attributeFilamentSpoolupTimeSeconds`, seconds.
pub const ATTR_SPOOL_SECONDS: i32 = 5783;
/// `dogma/const.py::attributeFilamentHighSecOnly`, boolean.
pub const ATTR_HIGHSEC_ONLY: i32 = 6213;
/// `dogma/const.py::attributeFilamentCharacterSPLimit`, skill points.
pub const ATTR_SP_LIMIT: i32 = 6214;
/// `dogma/const.py::attributeFilamentCharacterAgeLimit`, hours.
pub const ATTR_AGE_LIMIT: i32 = 6215;
