//! Client message keys and Simplified Chinese fallback text for planetary interaction.

pub const UNAVAILABLE: &str = "行星开发暂不可用。";
pub const INVALID_PLANET: &str = "无法读取该行星的信息。";
pub const INVALID_REQUEST: &str = "行星开发请求无效。";
pub const ACCESS_DENIED: &str = "您无权执行此行星开发操作。";
pub const INSUFFICIENT_CAPACITY: &str = "剩余容量不足，无法容纳这些货物。";
pub const NOT_READY: &str = "当前无法执行此行星开发操作，请稍后再试。";

// Colonies and pins
pub const MSG_CANNOT_MODIFY_ABANDONED_COLONY: &str = "CannotModifyAbandonedColony";
pub const MSG_CANNOT_BUILD_MULTIPLE_COMMAND_PINS: &str = "CannotBuildMultipleCommandPins";
pub const MSG_CANNOT_BUILD_COMMAND_PIN_WITHOUT_SHIP: &str = "CannotBuildCommandPinWithoutShip";
pub const MSG_CANNOT_BUILD_COMMAND_PIN: &str = "CannotBuildCommandPin";
pub const MSG_CANNOT_MANAGE_PLANET_WITHOUT_COMMAND_CENTER: &str =
    "CannotManagePlanetWithoutCommandCenter";
pub const MSG_INVALID_PIN_TYPE: &str = "InvalidPinType";
pub const MSG_CANNOT_CREATE_PIN_WRONG_PLANET_TYPE: &str = "CannotCreatePinWrongPlanetType";
pub const MSG_PIN_DOES_NOT_EXIST: &str = "PinDoesNotExist";
pub const MSG_CANNOT_ADD_TO_COLONY_CPU_USAGE_EXCEEDED: &str = "CannotAddToColonyCPUUsageExceeded";
pub const MSG_CANNOT_ADD_TO_COLONY_POWER_USAGE_EXCEEDED: &str =
    "CannotAddToColonyPowerUsageExceeded";
pub const MSG_CANNOT_BUILD_NOT_ENOUGH_CASH: &str = "CannotBuildNotEnoughCash";
pub const MSG_CANNOT_PLACE_COMMAND_CENTER_NOT_ENOUGH_SKILL: &str =
    "CannotPlaceCommandCenterNotEnoughSkill";
pub const MSG_CANNOT_PLACE_PIN_NOT_ENOUGH_SKILL: &str = "CannotPlacePinNotEnoughSkill";
pub const MSG_CANT_UPGRADE_COMMAND_CENTER_SKILL_REQUIRED: &str =
    "CantUpgradeCommandCenterSkillRequired";

// Links
pub const MSG_LINK_ALREADY_EXISTS: &str = "LinkAlreadyExists";
pub const MSG_CANNOT_LINK_PINS_TO_THEMSELVES: &str = "CannotLinkPinsToThemselves";
pub const MSG_LINK_DOES_NOT_EXIST: &str = "LinkDoesNotExist";
pub const MSG_CANNOT_UPGRADE_LINK_ALREADY_MAXED: &str = "CannotUpgradeLinkAlreadyMaxed";

// Routes and schematics
pub const MSG_CREATE_ROUTE_WITHOUT_COMMODITIES: &str = "CreateRouteWithoutCommodities";
pub const MSG_CREATE_ROUTE_TOO_SHORT: &str = "CreateRouteTooShort";
pub const MSG_CANNOT_ROUTE_TOO_MANY_WAYPOINTS: &str = "CannotRouteTooManyWaypoints";
pub const MSG_CANNOT_ROUTE_STORAGE_MUST_GO_TO_CONSUMER: &str = "CannotRouteStorageMustGoToConsumer";
pub const MSG_CANNOT_ROUTE_DESTINATION_WILL_NOT_ACCEPT: &str =
    "CannotRouteDestinationWillNotAccept";
pub const MSG_CREATE_ROUTE_COMMODITY_NOT_PRODUCED: &str = "CreateRouteCommodityNotProduced";
pub const MSG_CREATE_ROUTE_COMMODITY_PRODUCTION_TOO_SMALL: &str =
    "CreateRouteCommodityProductionTooSmall";
pub const MSG_CREATE_ROUTE_DESTINATION_CANNOT_ACCEPT_COMMODITY: &str =
    "CreateRouteDestinationCannotAcceptCommodity";
pub const MSG_ROUTE_FAILED_VALIDATION_PIN_DOES_NOT_EXIST: &str =
    "RouteFailedValidationPinDoesNotExist";
pub const MSG_ROUTE_FAILED_VALIDATION_LINK_DOES_NOT_EXIST: &str =
    "RouteFailedValidationLinkDoesNotExist";
pub const MSG_ROUTE_FAILED_VALIDATION_CANNOT_ROUTE_COMMODITIES: &str =
    "RouteFailedValidationCannotRouteCommodities";
pub const MSG_ROUTE_DOES_NOT_EXIST: &str = "RouteDoesNotExist";
pub const MSG_CANNOT_ASSIGN_SCHEMATIC_TO_PIN_TYPE: &str = "CannotAssignSchematicToPinType";
pub const MSG_INVALID_SCHEMATIC: &str = "InvalidSchematic";

// Extractor heads and programs
pub const MSG_PIN_DOES_NOT_HAVE_HEADS: &str = "PinDoesNotHaveHeads";
pub const MSG_CANNOT_ADD_HEAD_ALREADY_EXISTS: &str = "CannotAddHeadAlreadyExists";
pub const MSG_CANNOT_PLACE_HEAD_LIMIT_REACHED: &str = "CannotPlaceHeadLimitReached";
pub const MSG_CANNOT_PLACE_HEAD_TOO_FAR_AWAY: &str = "CannotPlaceHeadTooFarAway";
pub const MSG_CANNOT_REMOVE_HEAD_NOT_PRESENT: &str = "CannotRemoveHeadNotPresent";
pub const MSG_CANNOT_MOVE_HEAD_NOT_PRESENT: &str = "CannotMoveHeadNotPresent";
pub const MSG_CANT_INSTALL_PROGRAM_NEEDS_COOLDOWN: &str = "CantInstallProgramNeedsCooldown";

// Expedited transfers
pub const MSG_ROUTE_FAILED_VALIDATION_EXPEDITED_SOURCE_NOT_STORAGE: &str =
    "RouteFailedValidationExpeditedSourceNotStorage";
pub const MSG_ROUTE_FAILED_VALIDATION_EXPEDITED_SOURCE_LACKS_COMMODITY: &str =
    "RouteFailedValidationExpeditedSourceLacksCommodity";
pub const MSG_ROUTE_FAILED_VALIDATION_EXPEDITED_SOURCE_LACKS_COMMODITY_QTY: &str =
    "RouteFailedValidationExpeditedSourceLacksCommodityQty";
pub const MSG_ROUTE_FAILED_VALIDATION_EXPEDITED_DESTINATION_CANNOT_ACCEPT: &str =
    "RouteFailedValidationExpeditedDestinationCannotAccept";
pub const MSG_ROUTE_FAILED_VALIDATION_NO_BANDWIDTH_AVAILABLE: &str =
    "RouteFailedValidationNoBandwidthAvailable";
pub const MSG_ROUTE_FAILED_VALIDATION_EXPEDITED_SOURCE_NOT_READY: &str =
    "RouteFailedValidationExpeditedSourceNotReady";

// Orbital launches
pub const MSG_PLEASE_SELECT_COMMODITIES_TO_LAUNCH: &str = "PleaseSelectCommoditiesToLaunch";
pub const MSG_CANNOT_LAUNCH_WITHOUT_COLONY: &str = "CannotLaunchWithoutColony";
pub const MSG_CAN_ONLY_LAUNCH_FROM_COMMAND_CENTERS: &str = "CanOnlyLaunchFromCommandCenters";
pub const MSG_CANNOT_LAUNCH_COMMAND_PIN_NOT_READY: &str = "CannotLaunchCommandPinNotReady";
pub const MSG_CANNOT_LAUNCH_COMMODITIES_NOT_FOUND: &str = "CannotLaunchCommoditiesNotFound";

// Survey prompts. Keep the client catalogue spellings of Worhole and ToLow.
pub const MSG_PI_SKILL_REQUIRED_TO_SURVEY_PLANET_RESOURCES: &str =
    "PISkillRequiredToSurveyPlanetResources";
pub const MSG_PI_UNABLE_TO_SCAN_WORHOLE_SYSTEM_REMOTELY: &str =
    "PIUnableToScanWorholeSystemRemotely";
pub const MSG_PI_SKILL_LEVEL_TO_LOW_FOR_REMOTE_SENSING: &str = "PISkillLevelToLowForRemoteSensing";
pub const MSG_PI_SKILL_LEVEL_TO_LOW_FOR_REMOTE_SENSING_DISTANCE: &str =
    "PISkillLevelToLowForRemoteSensingDistance";
