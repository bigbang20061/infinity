//! Upwell custody and timers for ui/services/structure/structureDeployment.py.
//! game.structures references a single game.items root; no services or core installation.
use crate::{Error, Executor};
use tokio_postgres::Row;

#[derive(Debug, Clone, PartialEq)]
pub struct Structure {
    pub structure_id: i64,
    pub type_id: i64,
    pub owner_corp_id: i64,
    pub solar_system_id: i64,
    pub profile_id: i64,
    pub deployed_by: i64,
    pub created_at: i64,
    pub revision: i64,
    pub state: i64,
    pub upkeep_state: i64,
    pub reinforce_weekday: i64,
    pub reinforce_hour: i64,
    pub phase_generation: i64,
    pub unanchor_generation: i64,
    pub alliance_id: Option<i64>,
    pub timer_start: Option<i64>,
    pub timer_end: Option<i64>,
    pub unanchor_at: Option<i64>,
    pub core_item_id: Option<i64>,
    pub fuel_expires_at: Option<i64>,
    pub name: String,
    pub description: String,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f64,
}

fn decode(r: &Row) -> Structure {
    Structure {
        structure_id: r.get("structure_id"),
        type_id: r.get("type_id"),
        owner_corp_id: r.get("owner_corp_id"),
        solar_system_id: r.get("solar_system_id"),
        profile_id: r.get("profile_id"),
        deployed_by: r.get("deployed_by"),
        created_at: r.get("created_at"),
        revision: r.get("revision"),
        state: r.get("state"),
        upkeep_state: r.get("upkeep_state"),
        reinforce_weekday: r.get("reinforce_weekday"),
        reinforce_hour: r.get("reinforce_hour"),
        phase_generation: r.get("phase_generation"),
        unanchor_generation: r.get("unanchor_generation"),
        alliance_id: r.get("alliance_id"),
        timer_start: r.get("timer_start"),
        timer_end: r.get("timer_end"),
        unanchor_at: r.get("unanchor_at"),
        core_item_id: r.get("core_item_id"),
        fuel_expires_at: r.get("fuel_expires_at"),
        name: r.get("name"),
        description: r.get("description"),
        x: r.get("x"),
        y: r.get("y"),
        z: r.get("z"),
        yaw: r.get("yaw"),
    }
}

const SELECT: &str = "SELECT s.*, i.type_id::bigint AS type_id, COALESCE(i.name,'') AS name, c.alliance_id
    FROM game.structures s JOIN game.items i ON i.item_id=s.structure_id
    JOIN game.corporations c ON c.corporation_id=s.owner_corp_id";

pub async fn get(ex: &(impl Executor + ?Sized), id: i64) -> Result<Option<Structure>, Error> {
    let sql = format!("{SELECT} WHERE s.structure_id=$1");
    Ok(ex.query_opt(&sql, &[&id]).await?.as_ref().map(decode))
}

pub async fn lock(ex: &(impl Executor + ?Sized), id: i64) -> Result<Option<Structure>, Error> {
    let sql = format!("{SELECT} WHERE s.structure_id=$1 FOR UPDATE OF s,i");
    Ok(ex.query_opt(&sql, &[&id]).await?.as_ref().map(decode))
}

pub async fn by_owner(ex: &(impl Executor + ?Sized), id: i64) -> Result<Vec<Structure>, Error> {
    let sql = format!("{SELECT} WHERE s.owner_corp_id=$1 ORDER BY s.structure_id");
    Ok(ex.query(&sql, &[&id]).await?.iter().map(decode).collect())
}

pub async fn by_system(ex: &(impl Executor + ?Sized), id: i64) -> Result<Vec<Structure>, Error> {
    let sql = format!("{SELECT} WHERE s.solar_system_id=$1 ORDER BY s.structure_id");
    Ok(ex.query(&sql, &[&id]).await?.iter().map(decode).collect())
}

pub async fn by_ids(ex: &(impl Executor + ?Sized), id: &[i64]) -> Result<Vec<Structure>, Error> {
    let sql = format!("{SELECT} WHERE s.structure_id=ANY($1) ORDER BY s.structure_id");
    Ok(ex.query(&sql, &[&id]).await?.iter().map(decode).collect())
}

pub async fn by_systems(ex: &(impl Executor + ?Sized), id: &[i64]) -> Result<Vec<Structure>, Error> {
    let sql = format!("{SELECT} WHERE s.solar_system_id=ANY($1) ORDER BY s.structure_id");
    Ok(ex.query(&sql, &[&id]).await?.iter().map(decode).collect())
}

pub async fn pending(ex: &(impl Executor + ?Sized), id: i64) -> Result<Vec<Structure>, Error> {
    let sql = format!("{SELECT} WHERE s.structure_id>$1 AND (s.timer_end IS NOT NULL OR s.unanchor_at IS NOT NULL) ORDER BY s.structure_id LIMIT 256");
    Ok(ex.query(&sql, &[&id]).await?.iter().map(decode).collect())
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Package {
    pub item_id: i64,
    pub type_id: i32,
    pub owner_id: i64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// Caller filters by the current published SDE structure definitions.
pub async fn packages_by_system(ex: &(impl Executor + ?Sized), system: i64) -> Result<Vec<Package>, Error> {
    Ok(ex.query("SELECT item_id,type_id,owner_id,x,y,z FROM game.items i
        JOIN game.corporations c ON c.corporation_id=i.owner_id
        WHERE location_id=$1 AND flag_id=0 AND NOT singleton AND quantity=1
        AND x IS NOT NULL AND y IS NOT NULL AND z IS NOT NULL AND jump_clone_id IS NULL
        AND NOT EXISTS (SELECT FROM game.structures WHERE structure_id=i.item_id)
        ORDER BY item_id", &[&system]).await?.iter().map(|r| Package {
            item_id: r.get("item_id"), type_id: r.get("type_id"), owner_id: r.get("owner_id"),
            x: r.get("x"), y: r.get("y"), z: r.get("z"),
        }).collect())
}

pub async fn alliance(ex: &(impl Executor + ?Sized), corp: i64) -> Result<Option<i64>, Error> {
    Ok(ex.query_opt("SELECT alliance_id FROM game.corporations WHERE corporation_id=$1 AND NOT deleted", &[&corp])
        .await?.and_then(|r| r.get("alliance_id")))
}
