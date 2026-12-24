//! Startup-only assembly of sde_native.controltowerresources with resident inventory
//! types for eve/client/script/ui/inflight/moonmining.py. No live fuel state.
use crate::db::Db;
use infinity_sde::{starbases::Definitions, types::Types};
use infinity_storage::dao::sde::starbases as dao;

pub(crate) async fn load(db: &Db, types: &Types) -> anyhow::Result<Definitions> {
    Definitions::from_rows(dao::load(db).await?, types)
}
