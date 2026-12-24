//! Profile references and access projections for active structures.
//! Assignment callers require exact equality with the non-empty requested set.
use crate::{Error, Executor};

#[derive(Clone, Debug)]
pub struct StructureAccessContext {
    pub structure_id: i64,
    pub owner_corp_id: i64,
    pub profile_id: i64,
    pub type_id: i64,
    pub solar_system_id: i64,
    pub services_available: bool,
    pub online_service_ids: Vec<i64>,
}

#[derive(Clone, Copy, Debug)]
pub struct AffectedStructure {
    pub structure_id: i64,
    pub profile_id: i64,
    pub solar_system_id: i64,
}

pub async fn count_by_profile(ex: &(impl Executor + ?Sized), owner_corp_id: i64, profile_id: i64) -> Result<i64, Error> {
    Ok(ex.query_one("SELECT count(*) AS total FROM game.structures WHERE owner_corp_id=$1 AND profile_id=$2",
        &[&owner_corp_id, &profile_id]).await?.get("total"))
}

pub async fn load_access_context(ex: &(impl Executor + ?Sized), structure_id: i64) -> Result<Option<StructureAccessContext>, Error> {
    let row = ex.query_opt("SELECT s.owner_corp_id,s.profile_id,s.solar_system_id,i.type_id::bigint AS type_id,s.state
        FROM game.structures s JOIN game.items i ON i.item_id=s.structure_id WHERE s.structure_id=$1",
        &[&structure_id]).await?;
    Ok(row.map(|r| StructureAccessContext {
        structure_id,
        owner_corp_id: r.get("owner_corp_id"),
        profile_id: r.get("profile_id"),
        type_id: r.get("type_id"),
        solar_system_id: r.get("solar_system_id"),
        services_available: r.get::<_, i64>("state") == 110,
        // No service module can be brought online during the anchoring phase.
        online_service_ids: Vec::new(),
    }))
}

pub async fn list_by_profiles(ex: &(impl Executor + ?Sized), profile_ids: &[i64]) -> Result<Vec<AffectedStructure>, Error> {
    if profile_ids.is_empty() { return Ok(Vec::new()); }
    Ok(ex.query("SELECT structure_id,profile_id,solar_system_id FROM game.structures
        WHERE profile_id=ANY($1::bigint[]) ORDER BY structure_id", &[&profile_ids]).await?
        .into_iter().map(|r| AffectedStructure {
            structure_id: r.get("structure_id"),
            profile_id: r.get("profile_id"),
            solar_system_id: r.get("solar_system_id"),
        }).collect())
}

pub async fn assign_profile(tx: &(impl Executor + ?Sized), owner_corp_id: i64, structure_ids: &[i64], profile_id: i64) -> Result<Vec<i64>, Error> {
    if structure_ids.is_empty() { return Ok(Vec::new()); }
    // The caller already holds the destination profile. Lock instances in a stable
    // order and reject the whole batch if any ID is stale, foreign or duplicated.
    Ok(tx.query("WITH owned AS (
            SELECT structure_id FROM game.structures
            WHERE owner_corp_id=$1 AND structure_id=ANY($2::bigint[])
            ORDER BY structure_id FOR UPDATE
        )
        UPDATE game.structures s SET profile_id=$3,revision=s.revision+1
        FROM owned WHERE s.structure_id=owned.structure_id
          AND (SELECT count(*) FROM owned)=cardinality($2::bigint[])
        RETURNING s.structure_id", &[&owner_corp_id, &structure_ids, &profile_id]).await?
        .into_iter().map(|r| r.get("structure_id")).collect())
}
