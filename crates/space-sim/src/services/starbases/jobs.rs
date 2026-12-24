//! Durable lifecycle jobs, stale-lease checks and cold/offline reconstruction.
use super::*;
use std::{future::Future,pin::Pin};
use infinity_storage::jobs::Job;
use crate::db::Db;
const KIND:&str="starbase.deadline";
#[derive(Clone,Serialize,Deserialize,PartialEq)]
pub(super) struct Deadline {tower_id:i64,phase:String,due_ms:i64,lifecycle_generation:i64}
impl Deadline {
    pub(super) fn of(r:&Tower)->Option<Self>{
        Some(Self{tower_id:r.item_id,phase:r.phase.clone(),due_ms:r.due_ms?,lifecycle_generation:r.generation})
    }
    pub(super) fn id(&self)->String {format!("{KIND}:{}:{}:{}",self.tower_id,self.lifecycle_generation,self.due_ms)}
}
pub(crate) fn registration()->scheduler::Registration {scheduler::register(KIND,handle)}
pub(super) async fn schedule(ex:&(impl Executor+?Sized),r:&Tower)->Result<(),CallError>{
    if let Some(d)=Deadline::of(r){
        scheduler::schedule(ex,&Job{id:d.id(),kind:KIND.into(),due_at:filetime_from_unix_ms(d.due_ms),payload:serde_json::to_string(&d).map_err(db_err)?}).await?;
    }
    Ok(())
}
fn handle(_db:Db,world:Arc<World>,job:Job)->Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send>>{
    Box::pin(async move {
        let d:Deadline=serde_json::from_str(&job.payload)?;
        anyhow::ensure!(job.kind==KIND && job.id==d.id(),"invalid tower job");
        if let Some(row)=advance(&world,d.tower_id,Some(d)).await? {row.project(&world,false).await;}
        Ok(())
    })
}
async fn advance(world:&World,id:i64,expected:Option<Deadline>)->anyhow::Result<Option<Change>>{
    let sde=world.sde().clone();
    world.db().transaction(|tx,out:&mut Outbox|{
        let (sde,expected)=(sde.clone(),expected.clone());
        Box::pin(async move {
            let Some(mut r)=store::get(tx,id,true).await? else{return Ok(None)};
            if expected.is_some() && expected!=Deadline::of(&r){return Ok(None);}
            let mut settings=Settings::load(&r)?;
            if fuel::settle(tx,out,&sde,&mut r,&mut settings,now_ms()).await? || settings.needs_field(&r)!=settings.field_id.is_some() {
                return Ok(Some(save(tx,&mut r,&mut settings).await?));
            }
            if expected.is_none(){schedule(tx,&r).await?;}
            Ok(None)
        })
    },|result,out|async move {dispatch_world(result,out,world)}).await.map_err(|e:CallError|anyhow::anyhow!("tower deadline {id}: {e:?}"))
}
pub async fn recover(world:&World)->anyhow::Result<()>{
    for id in store::pending(world.db()).await? {advance(world,id,None).await?;}
    facilities::recover(world).await?;
    scheduler::wake();Ok(())
}
pub(crate) async fn cold(world:&World,system:i64)->anyhow::Result<Vec<Snapshot>>{
    let mut rows=store::system(world.db(),system).await?;
    let mut advanced=false;
    for r in &rows {
        if r.due_ms.is_some_and(|due|due<=now_ms()) {advance(world,r.item_id,None).await?;advanced=true;}
    }
    if advanced {scheduler::wake();rows=store::system(world.db(),system).await?;}
    rows.iter().map(|r|snapshot(r).map_err(|e|anyhow::anyhow!("tower snapshot: {e:?}"))).collect()
}
