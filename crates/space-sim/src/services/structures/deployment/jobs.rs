//! Upwell custody and timers for ui/services/structure/structureDeployment.py.
//! game.structures references a single game.items root; no services or core installation.
use super::*;
use crate::db::Db;
use infinity_storage::jobs::Job;
use std::{future::Future,pin::Pin,sync::Arc};

const PHASE:&str="structure.phase";
const UNANCHOR:&str="structure.unanchor";

pub(crate) fn registrations()->[scheduler::Registration;2]{
    [scheduler::register(PHASE,handle),scheduler::register(UNANCHOR,handle)]
}

#[derive(Clone,Copy,PartialEq,Eq,serde::Serialize,serde::Deserialize)]
pub(super) struct Deadline {
    item:i64, system:i64, born:i64, generation:i64, due:i64, phase:Option<i64>,
}
impl Deadline {
    pub(super) fn phase(r:&Structure)->Option<Self>{
        Some(Self{item:r.structure_id,system:r.solar_system_id,born:r.created_at,
            generation:r.phase_generation,due:r.timer_end?,phase:Some(r.state)})
    }
    pub(super) fn unanchor(r:&Structure)->Option<Self>{
        Some(Self{item:r.structure_id,system:r.solar_system_id,born:r.created_at,
            generation:r.unanchor_generation,due:r.unanchor_at?,phase:None})
    }
    fn kind(self)->&'static str { if self.phase.is_some(){PHASE}else{UNANCHOR} }
    pub(super) fn id(self)->String{format!("{}:{}:{}:{}",self.kind(),self.item,self.born,self.generation)}
    fn job(self)->Result<Job,CallError>{
        Ok(Job{id:self.id(),kind:self.kind().into(),due_at:self.due,payload:serde_json::to_string(&self).map_err(db_err)?})
    }
    pub(super) async fn schedule(self,tx:&impl Executor)->Result<(),CallError>{
        scheduler::schedule(tx,&self.job()?).await?;
        Ok(())
    }
}

pub async fn recover_deadlines(db:&Db)->Result<(),CallError>{
    let mut after=0;
    let now=filetime_now();
    loop {
        let page=store::pending(db,after).await?;
        for r in &page {
            after=r.structure_id;
            for d in [Deadline::phase(r),Deadline::unanchor(r)].into_iter().flatten(){
                dao::jobs::ensure_once(db,&d.job()?,now).await?;
            }
        }
        if page.len()<256 { return Ok(()); }
    }
}

/// Anchor boundaries are absolute; a cold system can miss both of them.
pub(super) fn advance(r:&mut Structure,now:i64)->Result<(),CallError>{
    while let Some(end)=r.timer_end.filter(|end|*end<=now) {
        match r.state {
            115=>{r.state=2;r.timer_start=Some(end);r.timer_end=Some(end+FILETIME_DAY);}
            2=>{r.state=102;r.timer_start=None;r.timer_end=None;}
            _=>return Err(invalid()),
        }
        r.phase_generation+=1;
    }
    Ok(())
}

async fn settle(tx:&impl Executor,d:Deadline)->Result<Option<(Structure,bool)>,CallError>{
    let Some(mut r)=store::lock(tx,d.item).await? else {return Ok(None)};
    let expected=if d.phase.is_some(){Deadline::phase(&r)}else{Deadline::unanchor(&r)};
    if expected!=Some(d){return Ok(None)}
    let now=filetime_now();
    require(now>=d.due)?;
    let packaged=r.unanchor_at.is_some_and(|due|due<=now);
    if packaged {
        require(store::package(tx,&r,now).await?)?;
        let other=if d.phase.is_some(){Deadline::unanchor(&r)}else{Deadline::phase(&r)};
        if let Some(other)=other {scheduler::cancel(tx,&other.id()).await?;}
    } else {
        advance(&mut r,now)?;
        require(store::save(tx,&mut r).await?)?;
        if let Some(next)=Deadline::phase(&r){next.schedule(tx).await?;}
    }
    Ok(Some((r,packaged)))
}

fn handle(db:Db,world:Arc<World>,job:Job)->Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send>>{
    Box::pin(async move {
        let d:Deadline=serde_json::from_str(&job.payload)?;
        anyhow::ensure!(job.id==d.id() && job.kind==d.kind() && job.due_at==d.due,"invalid structure deadline");
        let guard=world.lock_structures(d.system).await;
        let target=&world;
        let result=db.transaction(|tx,_:&mut Outbox|Box::pin(settle(tx,d)),
            |value,out|async move {dispatch_world(value,out,target)}).await.map_err(infinity_service::call::startup_call_error)?;
        if let Some((r,packaged))=result {
            scheduler::wake();
            notices::publish(&world,&r,if packaged{notices::Event::Removed}else{notices::Event::State});
            guard.publish(r,packaged).await?;
        }
        Ok(())
    })
}
