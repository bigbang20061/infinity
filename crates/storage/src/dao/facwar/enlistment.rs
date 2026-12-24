//! Direct militia enrollment and cooldown persistence for fwCharacterEnlistmentMgr.
//! Uses game.fw_character_enlistments; no eligibility policy or notifications.
use crate::{Error, Executor};

#[derive(Clone, Copy, Debug)]
pub struct Direct { pub direct_faction_id: Option<i64>, pub cooldown_until: i64 }
impl Direct {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { direct_faction_id: row.get("direct_faction_id"), cooldown_until: row.get("cooldown_until") }
    }
}
pub async fn get(ex: &(impl Executor + ?Sized), character: i64) -> Result<Option<Direct>, Error> {
    Ok(ex.query_opt("SELECT direct_faction_id,cooldown_until FROM game.fw_character_enlistments WHERE character_id=$1", &[&character]).await?.as_ref().map(Direct::from_row))
}
pub async fn join(ex: &(impl Executor + ?Sized), character: i64, faction: i64, now: i64) -> Result<bool, Error> {
    Ok(ex.execute("INSERT INTO game.fw_character_enlistments(character_id,direct_faction_id,enlisted_at,cooldown_until) VALUES($1,$2,$3,0) ON CONFLICT(character_id) DO UPDATE SET direct_faction_id=$2,enlisted_at=$3,cooldown_until=0 WHERE game.fw_character_enlistments.direct_faction_id IS NULL AND game.fw_character_enlistments.cooldown_until <= $3", &[&character,&faction,&now]).await? == 1)
}
pub async fn leave(ex: &(impl Executor + ?Sized), character: i64, faction: i64, due: i64) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.fw_character_enlistments SET direct_faction_id=NULL,enlisted_at=NULL,cooldown_until=$3 WHERE character_id=$1 AND direct_faction_id=$2", &[&character,&faction,&due]).await? == 1)
}
pub async fn clear_cooldown(ex: &(impl Executor + ?Sized), character: i64, expected: i64, now: i64) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.fw_character_enlistments SET cooldown_until=0 WHERE character_id=$1 AND cooldown_until=$2 AND cooldown_until>0 AND cooldown_until<=$3 AND direct_faction_id IS NULL", &[&character,&expected,&now]).await? == 1)
}
pub async fn any_direct(ex: &(impl Executor + ?Sized), characters: &[i64]) -> Result<bool, Error> {
    Ok(ex.query_opt("SELECT character_id FROM game.fw_character_enlistments WHERE character_id=ANY($1) AND direct_faction_id IS NOT NULL LIMIT 1", &[&characters]).await?.is_some())
}
