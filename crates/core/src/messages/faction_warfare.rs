//! Player-visible faction warfare refusals.

pub const UNAVAILABLE: &str = "势力战争暂未开放。";
pub const INVALID_FACTION: &str = "无效的参战势力。";
pub const DIRECT_CONFLICT: &str = "所属组织正在参战或申请参战，无法直接入伍。";
pub const COOLDOWN: &str = "退伍冷却时间尚未结束。";
pub const STANDING: &str = "对该势力的声望不足。";
pub const STATION: &str = "请停靠在目标势力允许入伍的空间站。";
pub const WHITELIST: &str = "军团未允许成员加入该势力。";
pub const NOT_ENLISTED: &str = "你尚未直接加入民兵。";
pub const AUTHORITY: &str = "只有所属组织的首席执行官或总监可以执行此操作。";
pub const ORGANIZATION_CONFLICT: &str = "组织已有参战状态或受到联盟参战限制。";
pub const DIRECT_MEMBER_CONFLICT: &str = "请先让直接入伍的成员自行退伍。";
pub const MEMBER_STANDING: &str = "组织成员的势力声望低于参战要求。";
pub const TRANSITION_STATE: &str = "当前参战状态不允许此操作。";
pub const MEMBERSHIP_CHANGED: &str = "组织成员关系已变化，请重试。";
pub const INVALID_REQUEST: &str = "无效的势力战争请求。";
pub const DONATIONS_UNAVAILABLE: &str = "战区枢纽捐献暂未开放。";
