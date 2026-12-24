//! Facility writes serialize under the current (or prospective) parent tower.
//! A detached facility keeps its item and inventory, never a moon claim.
use crate::{Error, Executor};
use tokio_postgres::Row;

#[derive(Clone, Debug)]
pub struct Facility {
    pub item_id: i64,
    pub type_id: i32,
    pub system_id: i64,
    pub corp_id: i64,
    pub alliance_id: Option<i64>,
    pub tower_id: Option<i64>,
    pub position: [f64; 3],
    pub phase: String,
    pub started_ms: Option<i64>,
    pub due_ms: Option<i64>,
    pub generation: i64,
    pub version: i64,
    pub usage: [i64; 3],
    pub hp: [f64; 3],
}
impl Facility {
    fn from_row(r: &Row) -> Self {
        Self {
            item_id:r.get("item_id"), type_id:r.get("facility_type"),
            system_id:r.get("system_id"), corp_id:r.get("corp_id"),
            alliance_id:r.get("alliance_id"), tower_id:r.get("tower_id"),
            position:[r.get("x"),r.get("y"),r.get("z")], phase:r.get("phase"),
            started_ms:r.get("started_ms"), due_ms:r.get("due_ms"),
            generation:r.get("generation"), version:r.get("version"),
            usage:[r.get("viewput"),r.get("viewputtake"),r.get("use_flag")],
            hp:[r.get("shield"),r.get("armor"),r.get("hull")],
        }
    }
}
const SELECT:&str="SELECT f.*,f.type_id::integer AS facility_type,c.alliance_id
    FROM game.starbase_facilities f JOIN game.corporations c ON c.corporation_id=f.corp_id";

pub async fn get(ex:&(impl Executor+?Sized), id:i64, lock:bool)->Result<Option<Facility>,Error>{
    let suffix=if lock {" FOR UPDATE OF f"} else {""};
    Ok(ex.query_opt(&format!("{SELECT} WHERE f.item_id=$1{suffix}"),&[&id]).await?.as_ref().map(Facility::from_row))
}
pub async fn system(ex:&(impl Executor+?Sized), id:i64)->Result<Vec<Facility>,Error>{
    Ok(ex.query(&format!("{SELECT} WHERE f.system_id=$1 ORDER BY f.item_id"),&[&id]).await?.iter().map(Facility::from_row).collect())
}
pub async fn children(ex:&(impl Executor+?Sized), id:i64)->Result<Vec<Facility>,Error>{
    Ok(ex.query(&format!("{SELECT} WHERE f.tower_id=$1 ORDER BY f.item_id"),&[&id]).await?.iter().map(Facility::from_row).collect())
}
/// Parent is already locked. Serialize cascade with independent HP writes.
pub async fn lock_children(ex:&(impl Executor+?Sized), id:i64)->Result<Vec<Facility>,Error>{
    Ok(ex.query(&format!("{SELECT} WHERE f.tower_id=$1 ORDER BY f.item_id FOR UPDATE OF f"),&[&id]).await?.iter().map(Facility::from_row).collect())
}
pub async fn pending(ex:&(impl Executor+?Sized))->Result<Vec<i64>,Error>{
    Ok(ex.query("SELECT item_id FROM game.starbase_facilities WHERE due_ms IS NOT NULL ORDER BY due_ms,item_id",&[]).await?.iter().map(|r|r.get("item_id")).collect())
}
pub async fn insert(ex:&(impl Executor+?Sized), item:&super::Item, p:[f64;3])->Result<(),Error>{
    ex.execute("WITH rev AS (SELECT nextval('game.starbase_versions') AS v)
        INSERT INTO game.starbase_facilities(item_id,type_id,system_id,corp_id,x,y,z,phase,generation,version)
        SELECT $1,$2,$3,$4,$5,$6,$7,'free',v,v FROM rev",
        &[&item.item_id,&i64::from(item.type_id),&item.location_id,&item.owner_id,&p[0],&p[1],&p[2]]).await?;
    Ok(())
}
pub async fn save(ex:&(impl Executor+?Sized), f:&Facility)->Result<Option<i64>,Error>{
    Ok(ex.query_opt("UPDATE game.starbase_facilities SET tower_id=$3,x=$4,y=$5,z=$6,phase=$7,
        started_ms=$8,due_ms=$9,generation=$10,version=nextval('game.starbase_versions'),
        viewput=$11,viewputtake=$12,use_flag=$13 WHERE item_id=$1 AND version=$2 RETURNING version",
        &[&f.item_id,&f.version,&f.tower_id,&f.position[0],&f.position[1],&f.position[2],&f.phase,
          &f.started_ms,&f.due_ms,&f.generation,&f.usage[0],&f.usage[1],&f.usage[2]]).await?.map(|r|r.get("version")))
}
pub async fn set_usage(ex:&(impl Executor+?Sized), f:&Facility, usage:[i64;3])->Result<bool,Error>{
    Ok(ex.execute("UPDATE game.starbase_facilities SET viewput=$4,viewputtake=$5,use_flag=$6
        WHERE item_id=$1 AND version=$2 AND tower_id=$3 AND phase IN ('anchored','onlining','online')",
        &[&f.item_id,&f.version,&f.tower_id,&usage[0],&usage[1],&usage[2]]).await?==1)
}
pub async fn save_hp(ex:&(impl Executor+?Sized), id:i64, version:i64, hp:[f64;3])->Result<bool,Error>{
    Ok(ex.execute("UPDATE game.starbase_facilities SET shield=$3,armor=$4,hull=$5 WHERE item_id=$1 AND version=$2",
        &[&id,&version,&hp[0],&hp[1],&hp[2]]).await?==1)
}
pub async fn remove(ex:&(impl Executor+?Sized), f:&Facility)->Result<bool,Error>{
    Ok(ex.execute("DELETE FROM game.starbase_facilities WHERE item_id=$1 AND version=$2 AND tower_id IS NULL AND phase='free'",
        &[&f.item_id,&f.version]).await?==1)
}
