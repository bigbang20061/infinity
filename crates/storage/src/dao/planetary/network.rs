//! Load only one eve/common/script/planet/colonyData.py network from game.pi_*.
//! Public projections intentionally exclude contents and do not advance simulation.
use crate::{Executor,Error};
use super::{Network,Point,Pin,Route};
use serde::de::DeserializeOwned;

fn decode<T:DeserializeOwned>(r:tokio_postgres::Row)->Result<T,Error>{
 serde_json::from_str(r.get("payload")).map_err(|e|Error::Progress(e.into()))
}
pub async fn load(ex:&(impl Executor+?Sized),owner:i64,planet:i64)->Result<Option<Network>,Error>{
 let Some(row)=ex.query_opt("SELECT level,last_sim_time,revision FROM game.pi_colonies WHERE owner_id=$1 AND planet_id=$2 FOR UPDATE",&[&owner,&planet]).await? else{return Ok(None)};
 let mut n=Network{owner,planet,level:row.get("level"),time:row.get("last_sim_time"),revision:row.get("revision"),..Default::default()};
 for r in ex.query("SELECT (to_jsonb(p)||jsonb_build_object('program',to_jsonb(g),
 'contents',coalesce((SELECT jsonb_object_agg(type_id,quantity) FROM game.pi_pin_contents WHERE pin_id=p.pin_id),'{}'),
 'heads',coalesce((SELECT jsonb_object_agg(head_id,to_jsonb(h)) FROM game.pi_heads h WHERE h.pin_id=p.pin_id),'{}')))::text AS payload
 FROM game.pi_pins p LEFT JOIN game.pi_programs g USING(pin_id) WHERE p.owner_id=$1 AND p.planet_id=$2",&[&owner,&planet]).await?{
  let p:Pin=decode(r)?; n.pins.insert(p.pin_id,p);
 }
 for r in ex.query("SELECT to_jsonb(r)::text AS payload FROM game.pi_routes r WHERE owner_id=$1 AND planet_id=$2",&[&owner,&planet]).await?{
  let route:Route=decode(r)?; n.routes.insert(route.route_id,route);
 }
 n.links=links(ex,owner,planet).await?;
 Ok(Some(n))
}
pub async fn links(ex:&(impl Executor+?Sized),owner:i64,planet:i64)->Result<std::collections::BTreeMap<(i64,i64),i64>,Error>{
 Ok(ex.query("SELECT endpoint_lo,endpoint_hi,level FROM game.pi_links WHERE owner_id=$1 AND planet_id=$2 ORDER BY endpoint_lo,endpoint_hi",&[&owner,&planet]).await?.into_iter().map(|r|((r.get("endpoint_lo"),r.get("endpoint_hi")),r.get("level"))).collect())
}
pub async fn colonies(ex:&(impl Executor+?Sized),owner:i64)->Result<Vec<(i64,i64)>,Error>{
 Ok(ex.query("SELECT planet_id,count(*) AS pins FROM game.pi_pins WHERE owner_id=$1 GROUP BY planet_id ORDER BY planet_id",&[&owner]).await?.into_iter().map(|r|(r.get("planet_id"),r.get("pins"))).collect())
}
pub struct PublicPin {pub id:i64,pub owner:i64,pub type_id:i32,pub point:Point,pub is_cc:bool,pub extracting:Option<i32>}
pub async fn public(ex:&(impl Executor+?Sized),planet:i64,owner:Option<i64>,now:i64)->Result<Vec<PublicPin>,Error>{
 Ok(ex.query("SELECT pin_id,owner_id,type_id::integer,latitude,longitude,is_cc,CASE WHEN p.active AND g.install_time<=$3 AND g.expiry_time>$3 THEN g.resource_type_id::integer END AS extracting FROM game.pi_pins p
 LEFT JOIN game.pi_programs g USING(pin_id) WHERE planet_id=$1 AND ($2::bigint IS NULL OR owner_id=$2) ORDER BY pin_id",&[&planet,&owner,&now]).await?.into_iter().map(|r|PublicPin{
 id:r.get("pin_id"),owner:r.get("owner_id"),type_id:r.get("type_id"),is_cc:r.get("is_cc"),point:Point{latitude:r.get("latitude"),longitude:r.get("longitude")},extracting:r.get("extracting")}).collect())
}
pub struct Segment {pub program_id:i64,pub head_id:i32,pub point:Point,pub head_radius:f64,pub install_time:i64,pub end_time:i64}
pub async fn segments(ex:&(impl Executor+?Sized),planet:i64,resource:i32)->Result<Vec<Segment>,Error>{
 Ok(ex.query("SELECT program_id,head_id::integer,latitude,longitude,head_radius,install_time,end_time FROM game.pi_depletions WHERE planet_id=$1 AND resource_type_id=$2 AND end_time>install_time ORDER BY program_id,head_id",&[&planet,&i64::from(resource)]).await?.into_iter().map(|r|Segment{
 program_id:r.get("program_id"),head_id:r.get("head_id"),point:Point{latitude:r.get("latitude"),longitude:r.get("longitude")},head_radius:r.get("head_radius"),install_time:r.get("install_time"),end_time:r.get("end_time")}).collect())
}
