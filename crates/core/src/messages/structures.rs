//! Player-visible structure management and access messages.
//! Mirrors action calls in `eve/client/script/ui/services/structure/`;
//! these texts read no database or other data source and do not implement gameplay.

pub const UNAVAILABLE: &str = "玩家建筑目前不可用。";
pub const STARBASE_UNAVAILABLE: &str = "星基地目前不可用。";
pub const INVALID_SETTING: &str = "建筑设置、数值或访问列表无效。";
pub const INVALID_BINDING: &str = "建筑或建筑配置不存在，或不属于你的军团。";
pub const TRANSFER_REFUSED: &str = "目标军团不接受建筑转让。";
pub const DEFAULT_PROFILE_NAME: &str = "默认建筑配置";
pub const DEFAULT_PROTECTED: &str = "请先将其他建筑配置设为默认配置。";
pub const MSG_IN_USE: &str = "CannotDeleteStructureProfileInUse";

/// Client structures/settings.py denial keys, indexed by setting, not service.
pub fn denial(setting: Option<i64>) -> &'static str {
    match setting {
        Some(3) => "StructureReprocessingDenied",
        Some(4) => "StructureMarketDenied",
        Some(17) => "StructureDefenseDenied",
        Some(19) => "StructureDockingDenied",
        Some(20) => "StructureCorpOfficesDenied",
        Some(23) => "StructureCloneBayDenied",
        Some(26) => "StructureReactionBiochemicalDenied",
        Some(27) => "StructureReactionHybridDenied",
        Some(28) => "StructureReactionCompositeDenied",
        Some(29) => "StructureManufacturingDenied",
        Some(30) => "StructureManufacturingCapitalDenied",
        Some(31) => "StructureManufacturingSuperCapitalDenied",
        Some(32) => "StructureResearchDenied",
        Some(33) => "StructureInventionDenied",
        Some(34) => "ActivateJumpBridgeDenied",
        Some(35) => "ConnectToCynoBeaconDenied",
        Some(36) => "AccessToAutoMoonMinerDenied",
        _ => "StructureGenericSettingDenied",
    }
}
pub const INVALID_TEXT: &str = "建筑配置名称应为1至30个字符，描述不得超过200个字符。";

pub fn copied_name(name: &str) -> String {
    let mut copy: String = name.chars().take(25).collect();
    copy.push_str(" Copy");
    copy
}
