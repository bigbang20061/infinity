//! game.customs_offices and the shared planet_orbitals slot behind menusvc.py.
//! False means abort the caller's entire transaction. Free gantries have a target
//! planet but never reserve it. No in-place replacement by another item.
use super::{Error,Executor,Office,FREE,GANTRY,POCO,ANCHORING};

pub async fn get(ex:&(impl Executor+?Sized),id:i64)->Result<Option<Office>,Error>{
    Ok(ex.query_opt("SELECT item_id,planet_id,system_id,owner_id,type_id,state,due,generation,updated_at,x,y,z
        FROM game.customs_offices WHERE item_id=$1",&[&id]).await?.as_ref().map(Office::from_row))
}
pub async fn lock(ex:&(impl Executor+?Sized),id:i64)->Result<Option<Office>,Error>{
    Ok(ex.query_opt("SELECT item_id,planet_id,system_id,owner_id,type_id,state,due,generation,updated_at,x,y,z
        FROM game.customs_offices WHERE item_id=$1 FOR UPDATE",&[&id]).await?.as_ref().map(Office::from_row))
}
pub async fn system(ex:&(impl Executor+?Sized),system:i64)->Result<Vec<Office>,Error>{
    Ok(ex.query("SELECT item_id,planet_id,system_id,owner_id,type_id,state,due,generation,updated_at,x,y,z
        FROM game.customs_offices WHERE system_id=$1 ORDER BY item_id",&[&system]).await?.iter().map(Office::from_row).collect())
}
pub async fn pending(ex:&(impl Executor+?Sized))->Result<Vec<Office>,Error>{
    Ok(ex.query("SELECT item_id,planet_id,system_id,owner_id,type_id,state,due,generation,updated_at,x,y,z
        FROM game.customs_offices WHERE due IS NOT NULL ORDER BY due,item_id",&[]).await?.iter().map(Office::from_row).collect())
}
struct Slot {planet:i64}
impl Slot {
    fn from_row(r:&tokio_postgres::Row)->Self {Self{planet:r.get("planet_id")}}
}
pub async fn occupied(ex:&(impl Executor+?Sized),planets:&[i64])->Result<Vec<i64>,Error>{
    Ok(ex.query("SELECT planet_id FROM game.planet_orbitals WHERE planet_id=ANY($1)",&[&planets]).await?.iter().map(|r|Slot::from_row(r).planet).collect())
}
async fn claim(ex:&(impl Executor+?Sized),r:&Office)->Result<bool,Error>{
    Ok(ex.execute("INSERT INTO game.planet_orbitals(planet_id,item_id,kind) VALUES ($1,$2,'customs') ON CONFLICT DO NOTHING",
        &[&r.planet_id,&r.item_id]).await?==1)
}
async fn release(ex:&(impl Executor+?Sized),r:&Office)->Result<bool,Error>{
    Ok(ex.execute("DELETE FROM game.planet_orbitals WHERE planet_id=$1 AND item_id=$2 AND kind='customs'",
        &[&r.planet_id,&r.item_id]).await?==1)
}
pub async fn insert(ex:&(impl Executor+?Sized),r:&Office)->Result<bool,Error>{
    if r.state!=FREE && !claim(ex,r).await? {return Ok(false)}
    Ok(ex.execute("INSERT INTO game.customs_offices(item_id,planet_id,system_id,owner_id,type_id,state,due,generation,updated_at,x,y,z)
        VALUES($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)",
        &[&r.item_id,&r.planet_id,&r.system_id,&r.owner_id,&r.type_id,&r.state,&r.due,&r.generation,&r.updated_at,&r.x,&r.y,&r.z]).await?==1)
}
pub async fn transition(ex:&(impl Executor+?Sized),old:&Office,new:&Office)->Result<bool,Error>{
    if new.state==ANCHORING && !claim(ex,old).await? {return Ok(false)}
    if new.state==FREE && !release(ex,old).await? {return Ok(false)}
    if old.type_id==GANTRY && new.type_id==POCO && ex.execute("UPDATE game.items SET type_id=$2
        WHERE item_id=$1 AND type_id=$3 AND location_id=$4 AND owner_id=$5 AND singleton AND quantity=1 AND flag_id=0",
        &[&old.item_id,&POCO,&GANTRY,&old.system_id,&old.owner_id]).await?!=1 {return Ok(false)}
    Ok(ex.execute("UPDATE game.customs_offices SET state=$2,type_id=$3,due=$4,generation=generation+1,updated_at=$5
        WHERE item_id=$1 AND state=$6 AND generation=$7 AND due IS NOT DISTINCT FROM $8 AND type_id=$9",
        &[&old.item_id,&new.state,&new.type_id,&new.due,&new.updated_at,&old.state,&old.generation,&old.due,&old.type_id]).await?==1)
}
pub async fn remove(ex:&(impl Executor+?Sized),r:&Office)->Result<bool,Error>{
    if r.state!=FREE && !release(ex,r).await? {return Ok(false)}
    Ok(ex.execute("DELETE FROM game.customs_offices WHERE item_id=$1 AND state=$2 AND generation=$3",
        &[&r.item_id,&r.state,&r.generation]).await?==1)
}
