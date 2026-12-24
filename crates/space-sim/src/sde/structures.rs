//! Assemble the immutable deployment catalogue once, after inventory and dogma.
use crate::db::Db;
use infinity_core::consts::CATEGORY_STRUCTURE;
use infinity_sde::{dogma::Dogma, structures::{Definitions, DEPLOYABLE_TYPES}, types::Types};
use infinity_storage::dao::sde::structures as dao;

pub(crate) async fn load(db: &Db, types: &Types, dogma: &Dogma) -> anyhow::Result<Definitions> {
    let components = dao::components(db, DEPLOYABLE_TYPES).await?;
    let blocked = dao::blocked_systems(db, CATEGORY_STRUCTURE).await?;
    Definitions::from_rows(types, dogma, components, blocked)?.with_beacons(dao::mining_beacons(db).await?)
}
