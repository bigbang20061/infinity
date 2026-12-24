//! Version-guarded delta writes for eve/common/script/planet/colonyData.py.
//! game.pi_* children share the locked colony revision; pressure survives abandonment.
//! No wallet or inventory operations. JSON is a statement parameter, never stored.
use crate::{Error,Executor};
use super::Network;
use serde_json::json;

pub async fn abandon(ex:&impl Executor,n:&Network)->Result<bool,Error>{
 truncate(ex,n,n.pins.values().filter_map(|p|p.program.map(|g|g.program_id)).collect()).await?;
 Ok(ex.execute("DELETE FROM game.pi_colonies WHERE owner_id=$1 AND planet_id=$2 AND revision=$3",&[&n.owner,&n.planet,&n.revision]).await?==1)
}
async fn truncate(ex:&impl Executor,n:&Network,ids:Vec<i64>)->Result<(),Error>{
 if !ids.is_empty(){
 ex.execute("UPDATE game.pi_depletions SET end_time=$3 WHERE planet_id=$1 AND program_id=ANY($2) AND end_time>$3 AND install_time<=$3",&[&n.planet,&ids,&n.time]).await?;
 }
 Ok(())
}

pub async fn delta(ex:&impl Executor,old:&Network,n:&Network)->Result<bool,Error>{
 let guarded=if old.revision==0 {
 ex.execute("INSERT INTO game.pi_colonies(owner_id,planet_id,level,last_sim_time,revision) VALUES($1,$2,$3,$4,1) ON CONFLICT DO NOTHING",&[&n.owner,&n.planet,&n.level,&n.time]).await?
 }else{
 ex.execute("UPDATE game.pi_colonies SET level=$3,last_sim_time=$4,revision=revision+1 WHERE owner_id=$1 AND planet_id=$2 AND revision=$5 AND last_sim_time<=$4",&[&n.owner,&n.planet,&n.level,&n.time,&old.revision]).await?
 };
 if guarded!=1{return Ok(false)}
 let stopped=old.pins.values().filter_map(|p|{
 let g=p.program?;
 (n.pins.get(&p.pin_id).and_then(|v|v.program)!=Some(g)).then_some(g.program_id)
 }).collect();
 truncate(ex,n,stopped).await?;
 let removed:Vec<_>=old.pins.keys().filter(|id|!n.pins.contains_key(*id)).copied().collect();
 if !removed.is_empty(){ex.execute("DELETE FROM game.pi_pins WHERE owner_id=$1 AND planet_id=$2 AND pin_id=ANY($3)",&[&n.owner,&n.planet,&removed]).await?;}
 let pins:Vec<_>=n.pins.values().filter(|p|old.pins.get(&p.pin_id)!=Some(*p)).collect();
 if !pins.is_empty(){
 let data=serde_json::to_string(&pins).map_err(|e|Error::Progress(e.into()))?;
 let count=ex.execute("INSERT INTO game.pi_pins AS p SELECT pin_id,$1,$2,type_id,is_cc,latitude,longitude,active,last_run_time,last_launch_time,schematic_id,has_received_inputs,received_inputs_last_cycle
 FROM jsonb_populate_recordset(NULL::game.pi_pins,$3::text::jsonb) ORDER BY pin_id
 ON CONFLICT(pin_id) DO UPDATE SET active=excluded.active,last_run_time=excluded.last_run_time,last_launch_time=excluded.last_launch_time,schematic_id=excluded.schematic_id,has_received_inputs=excluded.has_received_inputs,received_inputs_last_cycle=excluded.received_inputs_last_cycle
 WHERE p.owner_id=$1 AND p.planet_id=$2 AND p.type_id=excluded.type_id",&[&n.owner,&n.planet,&data]).await?;
 if count!=pins.len() as u64{return Ok(false)}
 ex.execute("WITH changed AS (SELECT value AS p,(value->>'pin_id')::bigint AS id FROM jsonb_array_elements($1::text::jsonb)),
 drop_contents AS (DELETE FROM game.pi_pin_contents c USING changed WHERE c.pin_id=id AND NOT ((p->'contents') ? c.type_id::text)),
 drop_heads AS (DELETE FROM game.pi_heads h USING changed WHERE h.pin_id=id AND NOT ((p->'heads') ? h.head_id::text)),
 drop_program AS (DELETE FROM game.pi_programs g USING changed WHERE g.pin_id=id AND p->>'program' IS NULL),
 contents AS (INSERT INTO game.pi_pin_contents AS c SELECT id,key::bigint,value::bigint FROM changed,jsonb_each_text(p->'contents') ORDER BY 1,2
 ON CONFLICT(pin_id,type_id) DO UPDATE SET quantity=excluded.quantity WHERE c.quantity<>excluded.quantity),
 heads AS (INSERT INTO game.pi_heads AS h SELECT id,key::bigint,(value->>'latitude')::float8,(value->>'longitude')::float8 FROM changed,jsonb_each(p->'heads') ORDER BY 1,2
 ON CONFLICT(pin_id,head_id) DO UPDATE SET latitude=excluded.latitude,longitude=excluded.longitude WHERE (h.latitude,h.longitude)<>(excluded.latitude,excluded.longitude)),
 programs AS (INSERT INTO game.pi_programs AS g SELECT id,program_id,resource_type_id,cycle_time,qty_per_cycle,install_time,expiry_time,head_radius FROM changed,jsonb_populate_record(NULL::game.pi_programs,NULLIF(p->'program','null'::jsonb)) WHERE p->>'program' IS NOT NULL ORDER BY 1
 ON CONFLICT(pin_id) DO UPDATE SET program_id=excluded.program_id,resource_type_id=excluded.resource_type_id,cycle_time=excluded.cycle_time,qty_per_cycle=excluded.qty_per_cycle,install_time=excluded.install_time,expiry_time=excluded.expiry_time,head_radius=excluded.head_radius WHERE g.program_id<>excluded.program_id RETURNING *)
 INSERT INTO game.pi_depletions(planet_id,resource_type_id,program_id,head_id,latitude,longitude,head_radius,install_time,end_time)
 SELECT $2,resource_type_id,program_id,key::bigint,(value->>'latitude')::float8,(value->>'longitude')::float8,head_radius,install_time,expiry_time FROM programs JOIN changed ON pin_id=id CROSS JOIN LATERAL jsonb_each(p->'heads') ORDER BY 2,3,4",&[&data,&n.planet]).await?;
 }
 if n.links!=old.links{
 let links=n.links.iter().map(|(&(lo,hi),&level)|json!({"endpoint_lo":lo,"endpoint_hi":hi,"level":level})).collect::<Vec<_>>();
 ex.execute("WITH edges AS (SELECT * FROM jsonb_populate_recordset(NULL::game.pi_links,$3::text::jsonb)), removed AS (DELETE FROM game.pi_links WHERE owner_id=$1 AND planet_id=$2 AND (endpoint_lo,endpoint_hi) NOT IN (SELECT endpoint_lo,endpoint_hi FROM edges))
 INSERT INTO game.pi_links AS l SELECT $1,$2,endpoint_lo,endpoint_hi,level FROM edges ORDER BY 3,4 ON CONFLICT(owner_id,planet_id,endpoint_lo,endpoint_hi) DO UPDATE SET level=excluded.level WHERE l.level<>excluded.level",&[&n.owner,&n.planet,&serde_json::Value::Array(links).to_string()]).await?;
 }
 if n.routes!=old.routes{
 let removed:Vec<_>=old.routes.keys().filter(|id|!n.routes.contains_key(*id)).copied().collect();
 let added:Vec<_>=n.routes.values().filter(|r|!old.routes.contains_key(&r.route_id)).collect();
 let data=serde_json::to_string(&added).map_err(|e|Error::Progress(e.into()))?;
 ex.execute("WITH removed AS (DELETE FROM game.pi_routes WHERE owner_id=$1 AND planet_id=$2 AND route_id=ANY($3)) INSERT INTO game.pi_routes SELECT route_id,$1,$2,path,commodity_type_id,quantity FROM jsonb_populate_recordset(NULL::game.pi_routes,$4::text::jsonb) ORDER BY 1",&[&n.owner,&n.planet,&removed,&data]).await?;
 }
 Ok(true)
}
