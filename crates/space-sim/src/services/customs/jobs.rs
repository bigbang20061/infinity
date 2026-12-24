//! game.jobs deadlines behind orbitalConfiguration.py and inSpaceBracket.py.
//! Per-phase identity makes cold catch-up and leased delivery interchangeable.
//! A timer never pulls an unloaded system into memory.
use super::*;
use crate::{db::Db,services::combat::groups_health::Condition};
use infinity_core::consts::{FILETIME_DAY,FILETIME_HOUR};
use infinity_storage::jobs::Job;
use std::{future::Future,pin::Pin,sync::Arc};

const KIND:&str="customs.deadline";
const DEFAULTS:Settings=Settings {hour:0,rates:[Some(0.10);7],standing:0.0,allow_alliance:false,allow_standings:true};

pub(crate) fn registration()->scheduler::Registration {scheduler::register(KIND,handle)}

#[derive(Clone,Copy,PartialEq,serde::Serialize,serde::Deserialize)]
struct Deadline {item:i64,system:i64,generation:i64,state:i32,due:i64}
impl Deadline {
    fn of(r:&Office)->Option<Self>{
        Some(Self{item:r.item_id,system:r.system_id,generation:r.generation,state:r.state,due:r.due?})
    }
    fn id(self)->String {format!("{KIND}:{}:{}:{}",self.item,self.generation,self.due)}
    fn job(self)->Result<Job,CallError>{
        Ok(Job{id:self.id(),kind:KIND.into(),due_at:self.due,payload:serde_json::to_string(&self).map_err(db_err)?})
    }
}

pub(super) async fn cancel(tx:&impl Executor,r:&Office)->Result<(),CallError>{
    if let Some(d)=Deadline::of(r){dao::jobs::cancel(tx,&d.id()).await?;}
    Ok(())
}

pub(super) async fn begin(tx:&impl Executor,r:&Office,state:i32,now:i64,due:i64)->Result<Office,CallError>{
    require(r.due.is_none() && due>now && matches!((r.type_id,r.state,state),
        (GANTRY,FREE,ANCHORING)|(GANTRY,ANCHORED,UPGRADING|UNANCHORING)|(POCO,ANCHORED,REINFORCED)))?;
    let new=Office{state,due:Some(due),generation:r.generation+1,updated_at:now,..*r};
    require(store::transition(tx,r,&new).await?)?;
    scheduler::schedule(tx,&Deadline::of(&new).ok_or_else(invalid)?.job()?).await?;
    Ok(new)
}

// dogma 1612 and 1613. Sample one offset per cycle, then take the first
// occurrence of that UTC time satisfying the one-day minimum, even at 00:00.
pub(super) fn exit_time(r:&Office,hour:i32,now:i64)->i64{
    let sample=(r.item_id as u64).wrapping_mul(0x9e3779b97f4a7c15)
        ^ (r.generation as u64).wrapping_mul(0xd1b54a32d192ed03);
    let jitter=((sample%7201) as i64-3600)*FILETIME_SECOND;
    let start=now+FILETIME_DAY;
    start+(i64::from(hour)*FILETIME_HOUR+jitter-start).rem_euclid(FILETIME_DAY)
}

pub(crate) async fn enter_reinforced(world:&World,id:i64,now:i64,condition:Condition)->anyhow::Result<()>{
    let row=world.db().transaction(|tx,_:&mut Outbox|{
        let condition=condition.clone();
        Box::pin(async move {
            let r=store::lock(tx,id).await?.ok_or_else(invalid)?;
            require(r.type_id==POCO)?;
            if r.state==REINFORCED {return Ok(r)}
            require(r.updated_at<=now)?;
            let settings=store::settings(tx,id).await?;
            let row=begin(tx,&r,REINFORCED,now,exit_time(&r,settings.hour,now)).await?;
            space::customs::save_condition(tx,&row,&condition).await?;
            Ok(row)
        })
    },|row,out|async move {dispatch_world(row,out,world)}).await
        .map_err(|e:CallError|anyhow::anyhow!("reinforcing orbital {id}: {e:?}"))?;
    scheduler::wake();
    world.project_customs(row,false).await
}

async fn advance(tx:&impl Executor,d:Deadline,now:i64,recovery:bool)->Result<Option<Office>,CallError>{
    let Some(r)=store::lock(tx,d.item).await? else{return Ok(None)};
    if Deadline::of(&r)!=Some(d){return Ok(None)}
    if d.due>now {
        scheduler::schedule(tx,&d.job()?).await?;
        return Ok(None)
    }
    let (state,type_id)=match (r.type_id,r.state){
        (GANTRY,ANCHORING)=>(ANCHORED,GANTRY),
        (GANTRY,UNANCHORING)=>(FREE,GANTRY),
        (GANTRY,UPGRADING)|(POCO,REINFORCED)=>(ANCHORED,POCO),
        _=>return Err(invalid()),
    };
    let new=Office{state,type_id,due:None,generation:r.generation+1,updated_at:now,..r};
    require(store::transition(tx,&r,&new).await?)?;
    if r.state==UPGRADING {
        space::customs::reset_condition(tx,d.item).await?;
        require(store::configure(tx,d.item,&DEFAULTS).await?)?;
    }
    if recovery {cancel(tx,&r).await?;}
    Ok(Some(new))
}

async fn settle(world:&World,d:Deadline,recovery:bool)->anyhow::Result<Option<Office>>{
    world.db().transaction(|tx,_:&mut Outbox|Box::pin(async move {
        advance(tx,d,filetime_now(),recovery).await
    }),|row,out|async move {dispatch_world(row,out,world)}).await
        .map_err(|e:CallError|anyhow::anyhow!("orbital deadline {}: {e:?}",d.item))
}
fn handle(_db:Db,world:Arc<World>,job:Job)->Pin<Box<dyn Future<Output=anyhow::Result<()>>+Send>>{
    Box::pin(async move {
        let d:Deadline=serde_json::from_str(&job.payload)?;
        anyhow::ensure!(job.kind==KIND && job.id==d.id(),"invalid customs deadline");
        let _snapshot=if d.state==UPGRADING && world.with(d.system,|_|()).await.is_some(){
            Some(world.lock_condition_snapshot(d.system).await?)
        } else {None};
        if let Some(row)=settle(&world,d,false).await? {
            world.project_customs(row,false).await?;
        }
        Ok(())
    })
}

pub async fn recover(world:&World)->anyhow::Result<()>{
    for d in store::pending(world.db()).await?.iter().filter_map(Deadline::of){
        settle(world,d,true).await?;
    }
    scheduler::wake();
    Ok(())
}
pub(crate) async fn cold(world:&World,system:i64)->anyhow::Result<Vec<Office>>{
    orbits::seed(world,system).await?;
    let rows=store::system(world.db(),system).await?;
    let now=filetime_now();
    let mut reload=false;
    for d in rows.iter().filter_map(Deadline::of).filter(|d|d.due<=now){
        settle(world,d,true).await?;
        reload=true;
    }
    if reload {return Ok(store::system(world.db(),system).await?)}
    Ok(rows)
}
#[cfg(all(test,feature="tests-services"))]
mod acceptance;
