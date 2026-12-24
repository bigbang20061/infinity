//! Upwell custody and timers for ui/services/structure/structureDeployment.py.
//! game.structures references a single game.items root; no services or core installation.
use super::*;
use jobs::Deadline;
use notices::Event;
use dao::wars::{self, War};

#[derive(Clone)]
pub(super) enum Change { Rename(String), Description(String), Start, Cancel, Transfer(i64) }

pub(super) fn hostile(w:&War, old:&[i64], new:&[i64], now:i64)->bool {
    w.state!=wars::State::Ended && w.starts_at<=now && w.finishes_at.is_none_or(|end|end>now)
        && ((old.contains(&w.declared_by) && new.contains(&w.against))
         || (new.contains(&w.declared_by) && old.contains(&w.against)))
}

async fn check_wars(tx:&impl Executor, old:i64, new:i64)->Result<Option<i64>,CallError>{
    let alliance=store::alliance(tx,new).await?;
    let mut owners=vec![old];
    owners.extend(store::alliance(tx,old).await?);
    let split=owners.len();
    owners.push(new);
    owners.extend(alliance);
    wars::lock_owners(tx,&owners).await?;
    let rows=wars::by_owners(tx,&owners).await?;
    let now=filetime_now();
    require(!rows.iter().any(|w|hostile(w,&owners[..split],&owners[split..],now)))?;
    Ok(alliance)
}

pub(super) fn unanchor(r:&mut Structure,start:bool,now:i64)->Result<Deadline,CallError>{
    require(matches!(r.state,102|110))?;
    if start {
        require(r.unanchor_at.is_none())?;
        r.unanchor_at=Some(now+7*FILETIME_DAY);
        r.unanchor_generation+=1;
        Deadline::unanchor(r).ok_or_else(invalid)
    } else {
        require(r.unanchor_at.is_some_and(|end|now<end))?;
        let old=Deadline::unanchor(r).ok_or_else(invalid)?;
        r.unanchor_at=None;
        r.unanchor_generation+=1;
        Ok(old)
    }
}

pub(super) async fn update(c:&Client,id:i64,mut change:Change)->Result<(),CallError>{
    let who=Identity::from_session(&c.session);
    let before=store::get(&c.db,id).await?.ok_or_else(invalid)?;
    let system=before.solar_system_id;
    let born=before.created_at;
    let (role,recipient)=match &mut change {
        Change::Transfer(new)=>{
            require(c.session.int("solarsystemid")==Some(system) && who.system_id==Some(system) && who.station_id.is_none())?;
            (ROLE_DIRECTOR,Some(*new))
        }
        Change::Rename(name)=>{
            let prefix=c.sde.map.system(system).and_then(|s|s.name.as_deref()).ok_or_else(invalid)?;
            *name=rpc::canonical_name(prefix,name)?;
            (ROLE_STATION_MANAGER,None)
        }
        Change::Description(_)=>(ROLE_STATION_MANAGER,None),
        Change::Start|Change::Cancel=>(ROLE_DIRECTOR,None),
    };
    let guard=c.world.lock_structures(system).await;
    let (r,event)=c.db.transaction(|tx,_:&mut Outbox|{
        let change=change.clone();
        Box::pin(async move {
            authorize(tx,who,recipient,role,recipient.is_some()).await?;
            let transfer=if let Some(new)=recipient {
                let alliance=check_wars(tx,who.corp_id,new).await?;
                Some((lock_binding(tx,new,None,true).await?,alliance))
            } else {None};
            let mut r=store::lock(tx,id).await?.ok_or_else(invalid)?;
            require(r.created_at==born && r.solar_system_id==system && r.owner_corp_id==who.corp_id)?;
            let now=filetime_now();
            let event=match change {
                Change::Rename(name)=>{
                    r.name=name;
                    require(store::rename(tx,&r).await?)?;
                    Event::Name
                }
                Change::Description(text)=>{r.description=text;Event::Metadata}
                Change::Start=>{
                    unanchor(&mut r,true,now)?.schedule(tx).await?;
                    Event::Metadata
                }
                Change::Cancel=>{
                    scheduler::cancel(tx,&unanchor(&mut r,false,now)?.id()).await?;
                    Event::Metadata
                }
                Change::Transfer(new)=>{
                    require(matches!(r.state,102|110) && r.unanchor_at.is_none())?;
                    let (binding,alliance)=transfer.ok_or_else(invalid)?;
                    require(dao::items::sovereignty::transfer_owner(tx,id,system,r.type_id as i32,who.corp_id,new).await?)?;
                    r.owner_corp_id=new;
                    r.alliance_id=alliance;
                    r.profile_id=binding.profile_id;
                    r.reinforce_weekday=binding.reinforce_weekday;
                    r.reinforce_hour=binding.reinforce_hour;
                    Event::Transfer(who.corp_id)
                }
            };
            require(store::save(tx,&mut r).await?)?;
            Ok::<_,CallError>((r,event))
        })
    },|value,out|async move {dispatch_world(value,out,&c.world)}).await?;
    if matches!(change,Change::Start|Change::Cancel){scheduler::wake();}
    notices::publish(&c.world,&r,event);
    guard.publish(r,false).await.map_err(db_err)
}
