//! Durable control towers. The tower row serializes lifecycle, settings and both
//! physical item bays. An advisory transaction lock serializes placement per system.
pub mod facilities;
pub mod control;
#[cfg(feature = "test-support")]
pub mod testing;

use crate::{Executor,Error};
use tokio_postgres::Row;
use super::items::loading::Item;

#[derive(Clone)]
pub struct Tower {
    pub item_id:i64, pub type_id:i32, pub corp_id:i64, pub system_id:i64,
    pub alliance_id:Option<i64>, pub moon_id:Option<i64>, pub position:[f64;3],
    pub phase:String, pub started_ms:Option<i64>, pub due_ms:Option<i64>,
    pub generation:i64, pub version:i64, pub settings:String,
}
impl Tower {
    fn from_row(r:&Row)->Self {
        Self {item_id:r.get("item_id"),type_id:r.get("tower_type"),corp_id:r.get("corp_id"),system_id:r.get("system_id"),
            alliance_id:r.get("alliance_id"),moon_id:r.get("moon_id"),position:[r.get("x"),r.get("y"),r.get("z")],
            phase:r.get("phase"),started_ms:r.get("started_ms"),due_ms:r.get("due_ms"),generation:r.get("generation"),version:r.get("version"),settings:r.get("config")}
    }
}
const SELECT:&str="SELECT t.*,t.type_id::integer AS tower_type,t.settings::text AS config,c.alliance_id
    FROM game.starbases t JOIN game.corporations c ON c.corporation_id=t.corp_id";

pub async fn get(ex:&(impl Executor+?Sized),id:i64,lock:bool)->Result<Option<Tower>,Error>{
    let suffix=if lock {" FOR UPDATE OF t"}else{""};
    Ok(ex.query_opt(&format!("{SELECT} WHERE t.item_id=$1{suffix}"),&[&id]).await?.as_ref().map(Tower::from_row))
}
pub async fn system(ex:&(impl Executor+?Sized),id:i64)->Result<Vec<Tower>,Error>{
    Ok(ex.query(&format!("{SELECT} WHERE t.system_id=$1 ORDER BY t.item_id"),&[&id]).await?.iter().map(Tower::from_row).collect())
}
pub async fn occupied(ex:&(impl Executor+?Sized),corp:i64)->Result<Vec<Tower>,Error>{
    Ok(ex.query(&format!("{SELECT} WHERE t.corp_id=$1 AND t.moon_id IS NOT NULL ORDER BY t.system_id,t.item_id"),&[&corp]).await?.iter().map(Tower::from_row).collect())
}
pub async fn pending(ex:&(impl Executor+?Sized))->Result<Vec<i64>,Error>{
    Ok(ex.query("SELECT item_id FROM game.starbases WHERE due_ms IS NOT NULL ORDER BY due_ms,item_id",&[]).await?.iter().map(|r|r.get("item_id")).collect())
}
pub async fn placement(ex:&(impl Executor+?Sized),system:i64)->Result<(),Error>{
    ex.query_one("SELECT pg_advisory_xact_lock(365,$1::bigint::integer) AS placement",&[&system]).await?;
    Ok(())
}
pub async fn insert(ex:&(impl Executor+?Sized),r:&Tower)->Result<(),Error>{
    ex.execute("WITH revision AS (SELECT nextval('game.starbase_versions') AS v)
        INSERT INTO game.starbases(item_id,type_id,system_id,corp_id,x,y,z,phase,generation,version,settings)
        SELECT $1,$2,$3,$4,$5,$6,$7,$8,v,v,$9::text::jsonb FROM revision",
        &[&r.item_id,&i64::from(r.type_id),&r.system_id,&r.corp_id,&r.position[0],&r.position[1],&r.position[2],&r.phase,&r.settings]).await?;
    Ok(())
}
pub async fn save(ex:&(impl Executor+?Sized),r:&Tower)->Result<Option<i64>,Error>{
    Ok(ex.query_opt("UPDATE game.starbases SET moon_id=$3,x=$4,y=$5,z=$6,phase=$7,started_ms=$8,due_ms=$9,generation=$10,
        settings=$11::text::jsonb,version=nextval('game.starbase_versions') WHERE item_id=$1 AND version=$2 RETURNING version",
        &[&r.item_id,&r.version,&r.moon_id,&r.position[0],&r.position[1],&r.position[2],&r.phase,&r.started_ms,&r.due_ms,&r.generation,&r.settings]).await?.map(|v|v.get("version")))
}
/// Loss-only custody return. No owner change, including for bound items.
pub async fn return_stack(ex:&(impl Executor+?Sized),i:&Item,station:i64,flag:i32)->Result<bool,Error>{
    Ok(ex.execute("UPDATE game.items SET location_id=$8,flag_id=$9,x=NULL,y=NULL,z=NULL
        WHERE item_id=$1 AND type_id=$2 AND owner_id=$3 AND location_id=$4 AND flag_id=$5
        AND quantity=$6 AND singleton=$7 AND jump_clone_id IS NULL",
        &[&i.item_id,&i.type_id,&i.owner_id,&i.location_id,&i.flag_id,&i.quantity,&i.singleton,&station,&flag]).await?==1)
}

/// Never leave unenumerated children of a removed inventory root.
pub async fn empty(ex:&(impl Executor+?Sized),tower:i64)->Result<bool,Error>{
    Ok(ex.query_opt("SELECT 1 FROM game.items WHERE location_id=$1 LIMIT 1",&[&tower]).await?.is_none())
}

/// Children have already been detached by the parent transaction.
pub async fn destroy(ex:&(impl Executor+?Sized),r:&Tower)->Result<bool,Error>{
    Ok(ex.execute("DELETE FROM game.starbases WHERE item_id=$1 AND version=$2",
        &[&r.item_id,&r.version]).await?==1)
}
pub async fn remove(ex:&(impl Executor+?Sized),r:&Tower)->Result<bool,Error>{
    Ok(ex.execute("DELETE FROM game.starbases WHERE item_id=$1 AND version=$2 AND moon_id IS NULL AND phase='free'",&[&r.item_id,&r.version]).await?==1)
}
/// Complete stack or tower recovery; the service rejects bound objects and
/// locks both physical parents before this guarded custody change.
pub async fn relocate(ex:&(impl Executor+?Sized),i:&Item,owner:i64,parent:i64,flag:i32)->Result<bool,Error>{
    Ok(ex.execute("UPDATE game.items SET owner_id=$8,location_id=$9,flag_id=$10,x=NULL,y=NULL,z=NULL
        WHERE item_id=$1 AND type_id=$2 AND owner_id=$3 AND location_id=$4 AND flag_id=$5 AND quantity=$6 AND singleton=$7
        AND jump_clone_id IS NULL AND NOT EXISTS(SELECT 1 FROM game.item_soul_bindings WHERE item_id=$1)",
        &[&i.item_id,&i.type_id,&i.owner_id,&i.location_id,&i.flag_id,&i.quantity,&i.singleton,&owner,&parent,&flag]).await?==1)
}
