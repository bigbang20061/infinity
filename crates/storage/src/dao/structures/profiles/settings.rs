//! Atomic settings replacement. Lock referenced groups before writing so a
//! concurrent delete sees every committed mapping before the FK cascade.
use crate::{Executor, Error};
use tokio_postgres::Row;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    pub setting_id: i64,
    pub group_id: i64,
    pub value: Option<String>,
}
impl Setting {
    fn from_row(r: &Row) -> Self {
        Self { setting_id: r.get("setting_id"), group_id: r.get("group_id"), value: r.get("value") }
    }
}

pub async fn list(ex: &(impl Executor + ?Sized), profile: i64) -> Result<Vec<Setting>, Error> {
    Ok(ex.query("SELECT setting_id, group_id, value::text AS value FROM game.structure_profile_settings
        WHERE profile_id = $1 ORDER BY setting_id, group_id", &[&profile]).await?.iter().map(Setting::from_row).collect())
}

pub async fn copy(ex: &(impl Executor + ?Sized), src: i64, dst: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.structure_profile_settings (profile_id, setting_id, group_id, value)
        SELECT $2, s.setting_id, s.group_id, s.value FROM game.structure_profile_settings s
        JOIN game.access_groups g USING (group_id) WHERE s.profile_id = $1 ORDER BY s.group_id FOR KEY SHARE OF g",
        &[&src, &dst]).await?;
    Ok(())
}

pub async fn replace(ex: &(impl Executor + ?Sized), profile: i64, rows: &[Setting]) -> Result<bool, Error> {
    let groups: Vec<_> = rows.iter().map(|r| r.group_id).collect();
    if !rows.is_empty() {
        let locked = ex.query("SELECT g.group_id FROM unnest($1::bigint[]) AS input(group_id)
            JOIN game.access_groups g USING (group_id) WHERE g.group_id > 0 ORDER BY g.group_id FOR KEY SHARE OF g",
            &[&groups]).await?;
        if locked.len() != rows.len() { return Ok(false); }
    }
    ex.execute("DELETE FROM game.structure_profile_settings WHERE profile_id = $1", &[&profile]).await?;
    if !rows.is_empty() {
        let ids: Vec<_> = rows.iter().map(|r| r.setting_id).collect();
        let values: Vec<_> = rows.iter().map(|r| r.value.as_deref()).collect();
        ex.execute("INSERT INTO game.structure_profile_settings (profile_id, setting_id, group_id, value)
            SELECT $1, setting_id, group_id, amount::numeric FROM unnest($2::bigint[], $3::bigint[], $4::text[])
            AS input(setting_id, group_id, amount)", &[&profile, &ids, &groups, &values]).await?;
    }
    Ok(true)
}

pub struct AffectedSetting {
    pub profile_id: i64,
    pub setting_id: i64,
}
impl AffectedSetting {
    fn from_row(r: &Row) -> Self {
        Self { profile_id: r.get("profile_id"), setting_id: r.get("setting_id") }
    }
}

pub async fn before_group_delete(ex: &(impl Executor + ?Sized), group: i64) -> Result<Vec<AffectedSetting>, Error> {
    ex.query_one("SELECT group_id FROM game.access_groups WHERE group_id = $1 FOR UPDATE", &[&group]).await?;
    Ok(ex.query("SELECT profile_id, setting_id FROM game.structure_profile_settings WHERE group_id = $1
        ORDER BY profile_id, setting_id FOR UPDATE", &[&group]).await?.iter().map(AffectedSetting::from_row).collect())
}
