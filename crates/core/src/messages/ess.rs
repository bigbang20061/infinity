//! Player-visible Encounter Surveillance System refusals, sent with CustomNotify.
//! Bank access, key selection and balance failures use the shared notification channel.

pub const UNAVAILABLE: &str = "遭遇监视系统当前不可用。";
pub const INVALID_REQUEST: &str = "遭遇监视系统请求无效。";
pub const LINK_REFUSED: &str = "无法连接遭遇监视系统，请检查舰船类型、距离和当前状态。";
pub const MAIN_BANK_EMPTY: &str = "主金库余额不足以发放一张加密债券。";
pub const RESERVE_BANK_LOCKED: &str = "储备金库尚未解锁。";
pub const RESERVE_BANK_OPEN: &str = "储备金库已经解锁。";
pub const KEY_UNAVAILABLE: &str = "舰船货舱中没有可用的储备金库钥匙。";
pub const WRONG_KEY: &str = "此钥匙无法解锁当前星系的储备金库。";
