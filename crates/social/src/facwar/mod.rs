//! Faction warfare enlistment and organization lifecycle business.
//! Mirrors fwCharacterEnlistmentMgr/facWarMgr using game.fw_* state, existing
//! corporation admission, raw standings and transaction outbox notifications.
//! Live actors, static loading and durable scheduler execution remain upper adapters.
pub mod membership;
pub mod organizations;
pub mod ranks;
pub mod statistics;
