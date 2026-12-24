//! Orbital records for eve/client/script/ui/shared/neocom/journal.py.
//! game.pi_launches is independent of colony deletion. Physical cleanup belongs to space.
use crate::{Error,Executor};
#[derive(Clone,Copy,Debug)]
pub struct Launch {
 pub launch_id:i64,pub item_id:i64,pub owner_id:i64,pub planet_id:i64,pub solar_system_id:i64,
 pub launch_time:i64,pub expires_at:i64,pub x:f64,pub y:f64,pub z:f64,
}
impl Launch {
 fn from_row(r:tokio_postgres::Row)->Self {Self {
 launch_id:r.get("launch_id"),item_id:r.get("item_id"),owner_id:r.get("owner_id"),planet_id:r.get("planet_id"),
 solar_system_id:r.get("solar_system_id"),launch_time:r.get("launch_time"),expires_at:r.get("expires_at"),
 x:r.get("x"),y:r.get("y"),z:r.get("z"),
 }}
}
pub async fn next_id(ex:&(impl Executor+?Sized))->Result<i64,Error>{
 crate::dao::items::npc_loot::reserve_ids(ex,1).await?.pop().ok_or(Error::StaleSnapshot("missing launch id"))
}
pub async fn insert(ex:&(impl Executor+?Sized),l:&Launch)->Result<(),Error>{
 ex.execute("INSERT INTO game.pi_launches(launch_id,item_id,owner_id,planet_id,solar_system_id,launch_time,expires_at,x,y,z) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)",
 &[&l.launch_id,&l.item_id,&l.owner_id,&l.planet_id,&l.solar_system_id,&l.launch_time,&l.expires_at,&l.x,&l.y,&l.z]).await?;
 Ok(())
}
pub async fn by_id(ex:&(impl Executor+?Sized),id:i64)->Result<Option<Launch>,Error>{
 Ok(ex.query_opt("SELECT * FROM game.pi_launches WHERE launch_id=$1",&[&id]).await?.map(Launch::from_row))
}
pub async fn by_item(ex:&(impl Executor+?Sized),item:i64)->Result<Option<Launch>,Error>{
 Ok(ex.query_opt("SELECT * FROM game.pi_launches WHERE item_id=$1",&[&item]).await?.map(Launch::from_row))
}
pub async fn active(ex:&(impl Executor+?Sized),system:i64,now:i64)->Result<Vec<Launch>,Error>{
 Ok(ex.query("SELECT * FROM game.pi_launches WHERE solar_system_id=$1 AND expires_at>$2 ORDER BY launch_id",&[&system,&now]).await?.into_iter().map(Launch::from_row).collect())
}
pub async fn history(ex:&(impl Executor+?Sized),owner:i64)->Result<Vec<Launch>,Error>{
 Ok(ex.query("SELECT * FROM game.pi_launches WHERE owner_id=$1 ORDER BY launch_time DESC,launch_id",&[&owner]).await?.into_iter().map(Launch::from_row).collect())
}
pub async fn collected(ex:&(impl Executor+?Sized),item:i64,now:i64)->Result<bool,Error>{
 Ok(ex.execute("DELETE FROM game.pi_launches WHERE item_id=$1 AND expires_at>$2",&[&item,&now]).await?==1)
}
pub async fn forget(ex:&(impl Executor+?Sized),owner:i64,id:i64,now:i64)->Result<bool,Error>{
 Ok(ex.execute("DELETE FROM game.pi_launches WHERE owner_id=$1 AND launch_id=$2 AND expires_at<=$3",&[&owner,&id,&now]).await?==1)
}
