//! Organization militia state for facWarMgr, stored in game.fw_organization_enlistments.
//! The service supplies admission locking, authorization and state transitions.
use crate::{Error, Executor};

/// Client appConst factional warfare corporation status values.
pub const JOINING: i64 = 0;
pub const ACTIVE: i64 = 1;
pub const LEAVING: i64 = 2;
#[derive(Clone, Debug)]
pub struct Organization {
    pub owner_id: i64, pub corporation_id: Option<i64>, pub alliance_id: Option<i64>,
    pub faction_id: i64, pub status: i64, pub start_date: i64, pub transition_at: Option<i64>,
}
impl Organization {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { owner_id: row.get("owner_id"), corporation_id: row.get("corporation_id"), alliance_id: row.get("alliance_id"), faction_id: row.get("faction_id"), status: row.get("status"), start_date: row.get("start_date"), transition_at: row.get("transition_at") }
    }
}
pub async fn get(ex: &(impl Executor + ?Sized), owner: i64) -> Result<Option<Organization>, Error> {
    Ok(ex.query_opt("SELECT owner_id,corporation_id,alliance_id,faction_id,status,start_date,transition_at FROM game.fw_organization_enlistments WHERE owner_id=$1", &[&owner]).await?.as_ref().map(Organization::from_row))
}
const CORPORATION_FROM: &str = "FROM game.corporations c
    LEFT JOIN game.alliances a ON a.alliance_id=c.alliance_id AND NOT a.deleted
    JOIN game.fw_organization_enlistments f ON f.owner_id=COALESCE(a.alliance_id,c.corporation_id)";
/// An alliance's pending state takes precedence over its corporation's own state.
pub async fn for_corporation(ex: &(impl Executor + ?Sized), corporation: i64) -> Result<Option<Organization>, Error> {
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!(
        "SELECT f.owner_id,f.corporation_id,f.alliance_id,f.faction_id,f.status,f.start_date,f.transition_at
        {CORPORATION_FROM} WHERE c.corporation_id=$1 AND NOT c.deleted"
    ));
    Ok(ex.query_opt(SQL.as_str(), &[&corporation]).await?.as_ref().map(Organization::from_row))
}
struct CorporationId { corporation_id: i64 }
impl CorporationId {
    fn from_row(row: &tokio_postgres::Row) -> Self { Self { corporation_id: row.get("corporation_id") } }
}
/// Live player corporations effectively enrolled in the faction, including alliance members.
/// A pending alliance never falls back to a corporation's independent enrollment.
pub async fn faction_corporations(ex: &(impl Executor + ?Sized), faction: i64) -> Result<Vec<i64>, Error> {
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!(
        "SELECT c.corporation_id {CORPORATION_FROM}
        WHERE NOT c.deleted AND f.faction_id=$1 AND f.status IN ($2,$3) ORDER BY c.corporation_id"
    ));
    Ok(ex.query(SQL.as_str(), &[&faction,&ACTIVE,&LEAVING]).await?.iter().map(|row| CorporationId::from_row(row).corporation_id).collect())
}
pub async fn insert(ex: &(impl Executor + ?Sized), row: &Organization) -> Result<bool, Error> {
    Ok(ex.execute("INSERT INTO game.fw_organization_enlistments(owner_id,corporation_id,alliance_id,faction_id,status,start_date,transition_at) VALUES($1,$2,$3,$4,$5,$6,$7) ON CONFLICT(owner_id) DO NOTHING", &[&row.owner_id,&row.corporation_id,&row.alliance_id,&row.faction_id,&row.status,&row.start_date,&row.transition_at]).await? == 1)
}
pub async fn update(ex: &(impl Executor + ?Sized), before: &Organization, after: &Organization) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.fw_organization_enlistments SET status=$5,start_date=$6,transition_at=$7 WHERE owner_id=$1 AND faction_id=$2 AND status=$3 AND transition_at IS NOT DISTINCT FROM $4", &[&before.owner_id,&before.faction_id,&before.status,&before.transition_at,&after.status,&after.start_date,&after.transition_at]).await? == 1)
}
pub async fn delete(ex: &(impl Executor + ?Sized), before: &Organization) -> Result<bool, Error> {
    Ok(ex.execute("DELETE FROM game.fw_organization_enlistments WHERE owner_id=$1 AND faction_id=$2 AND status=$3 AND transition_at IS NOT DISTINCT FROM $4", &[&before.owner_id,&before.faction_id,&before.status,&before.transition_at]).await? == 1)
}
