//! Faction warfare persistence for enlistment, organization deadlines and dashboard data.
//! Mirrors fwCharacterEnlistmentMgr/facWarMgr using game.fw_* tables.
//! Authorization, static data, transactions and notifications belong to callers.
pub mod enlistment;
pub mod complexes;
pub mod organizations;
pub mod ranks;
pub mod statistics;
pub mod systems;
