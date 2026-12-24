//! Persistent transitions. The reservation is the onlining row itself, not
//! a second counter. Never lock a child before its parent, including on replay.
use super::*;
use infinity_storage::jobs::Job;
use std::{future::Future,pin::Pin};
use crate::db::Db;

const KIND:&str="starbase.facility";
#[derive(Clone,Copy,PartialEq,Serialize,Deserialize)]
struct Deadline { id:i64, generation:i64, due:i64 }
impl Deadline {
    fn of(f:&Facility)->Option<Self>{
        Some(Self{id:f.item_id,generation:f.generation,due:f.due_ms?})
    }
    fn key(self)->String {format!("{KIND}:{}:{}:{}",self.id,self.generation,self.due)}
    async fn schedule(self,ex:&(impl Executor+?Sized))->Result<(),CallError>{
        scheduler::schedule(ex,&Job{id:self.key(),kind:KIND.into(),due_at:filetime_from_unix_ms(self.due),
            payload:serde_json::to_string(&self).map_err(db_err)?}).await?;
        Ok(())
    }
}
pub(crate) fn registration()->scheduler::Registration {scheduler::register(KIND,handle)}
fn handle(_:Db,world:Arc<World>,job:Job)->Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send>> {
    Box::pin(async move {
        let d:Deadline=serde_json::from_str(&job.payload)?;
        anyhow::ensure!(job.kind==KIND && job.id==d.key(),"invalid facility deadline");
        if let Some(row)=advance(&world,d.id,Some(d),None).await? {publish(&world,row).await;}
        Ok(())
    })
}
pub(crate) async fn publish(world:&World,row:Facility){
    scheduler::wake();
    if let Err(error)=world.project_facility(row,false).await {tracing::warn!(%error,"facility projection failed");}
}

pub(super) async fn change(ex:&(impl Executor+?Sized),f:&mut Facility,phase:&str,delay:Option<i64>)->Result<(),CallError>{
    if let Some(old)=Deadline::of(f){scheduler::cancel(ex,&old.key()).await?;}
    f.generation+=1;
    f.phase=phase.into();
    f.started_ms=delay.map(|_|now_ms());
    f.due_ms=f.started_ms.zip(delay).map(|(now,ms)|now+ms);
    if phase=="free" {f.tower_id=None;f.usage=[0;3];}
    f.version=rows::save(ex,f).await?.ok_or_else(invalid)?;
    if let Some(next)=Deadline::of(f){next.schedule(ex).await?;}
    Ok(())
}

/// Called inside the tower's transaction. A destroyed parent releases its
/// link, not custody. Only withdrawal and empty unanchoring remain possible.
pub(crate) async fn cascade(ex:&(impl Executor+?Sized),tower:i64,destroyed:bool)->Result<Vec<Facility>,CallError>{
    let mut changed=Vec::new();
    // Take a fresh, locked HP sample: independent facility checkpoints do
    // not advance the lifecycle version and may race a parent transition.
    for mut f in rows::lock_children(ex,tower).await? {
        if !destroyed && !matches!(f.phase.as_str(),"online"|"onlining"){continue;}
        if destroyed {f.tower_id=None;f.usage=[0;3];}
        change(ex,&mut f,"anchored",None).await?;
        changed.push(f);
    }
    Ok(changed)
}

async fn advance(world:&World,id:i64,expected:Option<Deadline>,disable_version:Option<i64>)->anyhow::Result<Option<Facility>>{
    world.db().transaction(|tx,_:&mut Outbox|Box::pin(async move {
        let Some(first)=rows::get(tx,id,false).await? else{return Ok(None)};
        let tower=match first.tower_id {Some(t)=>store::get(tx,t,true).await?,None=>None};
        let Some(mut f)=rows::get(tx,id,true).await? else{return Ok(None)};
        if f.tower_id!=tower.as_ref().map(|t|t.item_id) || f.version!=first.version {return Ok(None);}
        if let Some(v)=disable_version {
            if f.version!=v || f.hp[2]==0. {return Ok(None);}
            f.hp=[0.;3];
            require(rows::save_hp(tx,id,v,f.hp).await?)?;
            let phase=if f.phase=="free" {"free"}else{"anchored"};
            change(tx,&mut f,phase,None).await?;
        } else {
            let Some(d)=Deadline::of(&f) else{return Ok(None)};
            if expected.is_some_and(|e|e!=d){return Ok(None);}
            if d.due>now_ms(){d.schedule(tx).await?;return Ok(None);}
            let phase=match f.phase.as_str(){
                "anchoring"=>"anchored",
                "unanchoring"=>"free",
                "onlining" if tower.as_ref().is_some_and(powered) && f.hp[2]>0.=>"online",
                "onlining"=>"anchored",
                _=>return Err(invalid()),
            };
            change(tx,&mut f,phase,None).await?;
        }
        Ok(Some(f))
    }),|r,out|async move {dispatch_world(r,out,world)}).await.map_err(|e:CallError|anyhow::anyhow!("facility {id}: {e:?}"))
}
pub(crate) async fn disable(world:&World,id:i64,version:i64)->anyhow::Result<()>{
    if let Some(row)=advance(world,id,None,Some(version)).await?{publish(world,row).await;}
    Ok(())
}
pub(crate) async fn recover(world:&World)->anyhow::Result<()>{
    for id in rows::pending(world.db()).await? {advance(world,id,None,None).await?;}
    scheduler::wake();Ok(())
}
pub(crate) async fn cold(world:&World,system:i64)->anyhow::Result<Vec<Facility>>{
    let list=rows::system(world.db(),system).await?;
    let mut refresh=false;
    for f in &list {
        if f.due_ms.is_some_and(|due|due<=now_ms()) {
            advance(world,f.item_id,None,None).await?;
            refresh=true;
        }
    }
    if refresh {Ok(rows::system(world.db(),system).await?)} else {Ok(list)}
}
