//! Durable warzone authority for fwWarzoneSvc and fwVictoryPointMgr.
//! Uses game.fw_systems only; static map policy and wire projection belong to callers.
use crate::{Error, Executor};
#[derive(Clone, Debug)]
pub struct System {
    pub system_id: i64, pub occupier_id: i64, pub vp_score: i64,
    pub vp_threshold: i64, pub date_taken: Option<i64>, pub system_lp: i64,
}
impl System {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { system_id: row.get("system_id"), occupier_id: row.get("occupier_id"), vp_score: row.get("vp_score"), vp_threshold: row.get("vp_threshold"), date_taken: row.get("date_taken"), system_lp: row.get("system_lp") }
    }
}
pub async fn all(ex: &(impl Executor + ?Sized)) -> Result<Vec<System>, Error> {
    Ok(ex.query("SELECT system_id,occupier_id,vp_score,vp_threshold,date_taken,system_lp FROM game.fw_systems ORDER BY system_id", &[]).await?.iter().map(System::from_row).collect())
}
pub async fn get(ex: &(impl Executor + ?Sized), system: i64) -> Result<Option<System>, Error> {
    Ok(ex.query_opt("SELECT system_id,occupier_id,vp_score,vp_threshold,date_taken,system_lp FROM game.fw_systems WHERE system_id=$1", &[&system]).await?.as_ref().map(System::from_row))
}
pub async fn lock(ex: &(impl Executor + ?Sized), system: i64) -> Result<Option<System>, Error> {
    Ok(ex.query_opt("SELECT system_id,occupier_id,vp_score,vp_threshold,date_taken,system_lp FROM game.fw_systems WHERE system_id=$1 FOR UPDATE", &[&system]).await?.as_ref().map(System::from_row))
}
pub async fn seed(ex: &(impl Executor + ?Sized), rows: &[System]) -> Result<(), Error> {
    for row in rows {
        ex.execute("INSERT INTO game.fw_systems(system_id,occupier_id,vp_score,vp_threshold,date_taken,system_lp) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(system_id) DO NOTHING", &[&row.system_id,&row.occupier_id,&row.vp_score,&row.vp_threshold,&row.date_taken,&row.system_lp]).await?;
    }
    Ok(())
}
pub async fn update(ex: &(impl Executor + ?Sized), before: &System, after: &System) -> Result<bool, Error> {
    if before.system_id != after.system_id { return Ok(false); }
    Ok(ex.execute("UPDATE game.fw_systems SET occupier_id=$7,vp_score=$8,vp_threshold=$9,date_taken=$10,system_lp=$11 WHERE system_id=$1 AND occupier_id=$2 AND vp_score=$3 AND vp_threshold=$4 AND date_taken IS NOT DISTINCT FROM $5 AND system_lp=$6", &[&before.system_id,&before.occupier_id,&before.vp_score,&before.vp_threshold,&before.date_taken,&before.system_lp,&after.occupier_id,&after.vp_score,&after.vp_threshold,&after.date_taken,&after.system_lp]).await? == 1)
}
