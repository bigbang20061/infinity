//! Corporation-owned structure profiles. Mutations run under the caller's
//! corporation lock, then lock any existing profile before modifying it.
pub mod defaults;
pub mod evaluation;
pub mod settings;

use crate::{Error, Executor};
use tokio_postgres::Row;

#[derive(Clone, Debug)]
pub struct Profile {
    pub profile_id: i64,
    pub name: String,
    pub description: String,
    pub is_default: bool,
}
impl Profile {
    fn from_row(row: &Row) -> Self {
        Self { profile_id: row.get("profile_id"), name: row.get("name"),
            description: row.get("description"), is_default: row.get("is_default") }
    }
}

pub async fn lock_corporation(ex: &(impl Executor + ?Sized), corp: i64) -> Result<bool, Error> {
    use infinity_core::consts::{MIN_PLAYER_CORPORATION_ID, MAX_PLAYER_CORPORATION_ID};
    if !(MIN_PLAYER_CORPORATION_ID..=MAX_PLAYER_CORPORATION_ID).contains(&corp) { return Ok(false); }
    crate::dao::corporations::shares::lock_issuer(ex, corp).await
}

pub async fn list(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Vec<Profile>, Error> {
    Ok(ex.query("SELECT profile_id, name, description, is_default FROM game.structure_profiles
        WHERE owner_corp_id = $1 ORDER BY profile_id", &[&corp]).await?.iter().map(Profile::from_row).collect())
}

pub async fn lock(ex: &(impl Executor + ?Sized), corp: i64, profile: i64) -> Result<Option<Profile>, Error> {
    Ok(ex.query_opt("SELECT profile_id, name, description, is_default FROM game.structure_profiles
        WHERE owner_corp_id = $1 AND profile_id = $2 FOR UPDATE", &[&corp, &profile]).await?.as_ref().map(Profile::from_row))
}

pub async fn lock_default(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Option<Profile>, Error> {
    Ok(ex.query_opt("SELECT profile_id, name, description, is_default FROM game.structure_profiles
        WHERE owner_corp_id = $1 AND is_default FOR UPDATE", &[&corp]).await?.as_ref().map(Profile::from_row))
}

pub async fn create(ex: &(impl Executor + ?Sized), corp: i64, name: &str, description: &str) -> Result<i64, Error> {
    let row = ex.query_one("INSERT INTO game.structure_profiles (owner_corp_id, name, description)
        VALUES ($1, $2, $3) RETURNING profile_id, name, description, is_default", &[&corp, &name, &description]).await?;
    Ok(Profile::from_row(&row).profile_id)
}

/// No character is required for a transfer recipient. A concurrent roster
/// lookup can create the same group; read its ID in a fresh statement snapshot.
pub async fn seed_default(ex: &(impl Executor + ?Sized), corp: i64, name: &str, dock: i64) -> Result<i64, Error> {
    ex.execute("INSERT INTO game.access_groups (creator_id, name)
        SELECT corporation_id, name FROM game.corporations WHERE corporation_id = $1 AND NOT deleted
        AND NOT EXISTS (SELECT 1 FROM game.access_groups WHERE creator_id = $1)
        ON CONFLICT DO NOTHING", &[&corp]).await?;
    let row = ex.query_one("WITH profile AS (
        INSERT INTO game.structure_profiles (owner_corp_id, name, is_default) VALUES ($1, $2, true)
        RETURNING profile_id, name, description, is_default
    ), seeded AS (
        INSERT INTO game.structure_profile_settings (profile_id, setting_id, group_id)
        SELECT p.profile_id, $3::bigint, g.group_id FROM profile p CROSS JOIN game.access_groups g
        WHERE g.creator_id = $1 RETURNING profile_id
    ) SELECT p.profile_id, p.name, p.description, p.is_default FROM profile p JOIN seeded USING (profile_id)",
        &[&corp, &name, &dock]).await?;
    Ok(Profile::from_row(&row).profile_id)
}

pub async fn update(ex: &(impl Executor + ?Sized), corp: i64, profile: i64, name: &str, description: &str) -> Result<bool, Error> {
    Ok(ex.execute("UPDATE game.structure_profiles SET name = $3, description = $4
        WHERE owner_corp_id = $1 AND profile_id = $2", &[&corp, &profile, &name, &description]).await? == 1)
}

pub async fn delete(ex: &(impl Executor + ?Sized), corp: i64, profile: i64) -> Result<bool, Error> {
    Ok(ex.execute("DELETE FROM game.structure_profiles WHERE owner_corp_id = $1 AND profile_id = $2
        AND NOT is_default", &[&corp, &profile]).await? == 1)
}

pub async fn set_default(ex: &(impl Executor + ?Sized), corp: i64, profile: i64) -> Result<bool, Error> {
    ex.execute("UPDATE game.structure_profiles SET is_default = false WHERE owner_corp_id = $1 AND is_default
        AND profile_id <> $2 AND EXISTS (SELECT 1 FROM game.structure_profiles WHERE owner_corp_id = $1 AND profile_id = $2)",
        &[&corp, &profile]).await?;
    Ok(ex.execute("UPDATE game.structure_profiles SET is_default = true WHERE owner_corp_id = $1 AND profile_id = $2",
        &[&corp, &profile]).await? == 1)
}
