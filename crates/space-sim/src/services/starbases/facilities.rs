//! POS children (playerOwned.py, moonmining.py, invControllers.py). A tower
//! lock serializes child admission, power reservations and permission changes.
use super::*;
use store::facilities::{self as rows,Facility};
use crate::services::{combat::loaded::LoadedHolds,inventory::stacks};
use infinity_core::consts::{ROLE_DIRECTOR,ROLE_HANGAR_CAN_QUERY_1,ROLE_HANGAR_CAN_TAKE_1};
mod deadlines;
mod inventory;
mod placement;
#[cfg(all(test,feature="tests-services"))]
mod tests;
pub(crate) use deadlines::{registration,recover,cold,cascade,disable,publish};
pub(crate) use inventory::{inventory,bind,scoop,capacity};
pub(crate) use placement::{deploy,anchor,dogma};

fn catalogue(group:i64,id:i32)->bool {
    match group {
        363=>matches!(id,12237|24646),
        471=>id==17621,
        417|426|430|449=>id!=16867,
        444=>(17184..=17187).contains(&id),
        840=>id==27676,
        _=>false,
    }
}
pub(crate) fn released(sde:&Sde,id:i32)->bool {
    sde.types.get(id).and_then(|t|t.group_id).is_some_and(|g|catalogue(i64::from(g),id))
}
fn radius(sde:&Sde,id:i32)->Result<f64,CallError>{
    require(released(sde,id))?;
    sde.types.get(id).and_then(|t|t.radius).filter(|r|r.is_finite() && *r>0.).ok_or_else(invalid)
}
fn powered(t:&Tower)->bool {
    t.phase=="online" && t.due_ms.is_some_and(|due|due>now_ms())
}

struct Rights { same:bool, allied:bool, roles:i64, divisions:i64 }
impl Rights {
    async fn load(ex:&(impl Executor+?Sized),who:Identity,owner:i64,alliance:Option<i64>)->Result<Self,CallError>{
        let a=corporation::load(ex,who.char_id).await?.ok_or_else(invalid)?;
        require(a.live && a.character>0 && a.corporation==who.corp_id && owner>0)?;
        let same=owner==a.corporation;
        let allied=if let Some(id)=alliance.filter(|id|*id>0 && !same){
            dao::alliances::members(ex,id).await?.iter().any(|m|m.corporation==who.corp_id)
        } else {false};
        Ok(Self{same,allied,roles:a.roles[0],divisions:a.roles[0]|a.roles[3]})
    }
    fn allows(&self,level:i64)->bool {
        if !(0..=3).contains(&level){return false;}
        if !self.same {return level==2 && self.allied;}
        self.roles & (CONFIG|ROLE_DIRECTOR)!=0 || matches!(level,1|2) || level==3 && self.roles & FUEL!=0
    }
    fn division(&self,flag:i32,take:bool)->bool {
        if !self.same || !(115..=121).contains(&flag){return false;}
        let mask=(ROLE_HANGAR_CAN_QUERY_1 | if take {ROLE_HANGAR_CAN_TAKE_1} else {0}) << (flag-115);
        self.roles & ROLE_DIRECTOR!=0 || self.divisions & mask==mask
    }
}
async fn pilot(ex:&(impl Executor+?Sized),who:Identity,owner:i64)->Result<(),CallError>{
    let mut corps=[who.corp_id,owner];corps.sort_unstable();
    let corps=if corps[0]==corps[1]{&corps[..1]}else{&corps[..]};
    require(dao::corporations::registry::lock_admission(ex,&[],corps,&[who.char_id]).await?)?;
    let current=dao::characters::ship::current(ex,who.char_id).await?.ok_or_else(invalid)?;
    require(current.station.is_none() && current.system==who.system_id && current.ship==who.ship_id && current.corporation==who.corp_id)
}

#[derive(Clone,Copy)]
struct Sample {
    access:Access, owner:i64, parent:Option<(i64,i64)>, recovery:bool,
}
impl Sample {
    async fn new(c:&Client,f:&Facility,cargo:bool,boarding:bool)->Result<Self,CallError>{
        let who=Identity::from_session(&c.session);
        require(c.session.int("solarsystemid")==Some(f.system_id))?;
        Self::sample(who,&c.db,&c.world,&c.sde,f,cargo,boarding).await
    }
    async fn sample(who:Identity,db:&crate::db::Db,world:&World,sde:&Sde,f:&Facility,cargo:bool,boarding:bool)->Result<Self,CallError>{
        let ship=who.ship_id.ok_or_else(invalid)?;
        let system=who.system_id.ok_or_else(invalid)?;
        let id=f.item_id;
        require(who.system_id==Some(system) && who.station_id.is_none() && f.system_id==system)?;
        let parent=match f.tower_id {
            Some(t)=>Some(store::get(db,t,false).await?.ok_or_else(invalid)?),None=>None,
        };
        let (p,r,position)=world.starbase_position(system,ship,who.char_id,Some(id),None).await.map_err(|_|invalid())?;
        let position=position.ok_or_else(invalid)?;
        let distance=space::dist(p,position)-r-radius(sde,f.type_id)?;
        require(distance.is_finite() && position==f.position)?;
        let recovery=f.phase=="anchored" && (parent.is_none() || f.hp[2]==0.);
        if cargo {
            let battery=control::effect(sde,f.type_id).is_some();
            require(matches!(f.type_id,17621|12237|24646) || battery && !boarding)?;
            let mut in_field=false;
            if !recovery {
                let t=parent.as_ref().ok_or_else(invalid)?;
                let tower=t.item_id;
                require(f.phase=="online" && f.hp[2]>0. && (powered(t)||t.phase=="reinforced"))?;
                // Outside batteries use the bay ACL plus local ship reach;
                // a field password is neither required nor inventory authority.
                require(world.with(system,move|s|if battery {s.battery_access(id,tower)}else{
                    s.facility_access(ship,id,tower) && (!boarding || s.force_field_member(ship,tower))
                }).await==Some(true))?;
                let spec=sde.starbases.deployable(t.type_id).ok_or_else(invalid)?;
                in_field=space::dist(p,t.position)<spec.shield_radius;
            }
            // Batteries have no maxOperationalDistance. Use the same surface
            // reach as physical tower cargo, not the gunner's remote range.
            let range=if battery {2500.}else{sde.types.get(f.type_id).and_then(|t|t.attribute(715)).ok_or_else(invalid)?};
            require(distance<=range || f.type_id==17621 && in_field)?;
        }else{require(distance<=if f.phase=="free" {30000.} else {300000.})?;}
        Ok(Self{access:Access{who,ship,system,id,version:f.version,position},owner:f.corp_id,
            parent:parent.map(|t|(t.item_id,t.version)),recovery})
    }
    async fn lock(self,ex:&(impl Executor+?Sized))->Result<(Facility,Option<Tower>,Rights),CallError>{
        let a=self.access;
        pilot(ex,a.who,self.owner).await?;
        let tower=if let Some((id,v))=self.parent {
            let t=store::get(ex,id,true).await?.ok_or_else(invalid)?;
            require(t.version==v && t.corp_id==self.owner && t.system_id==a.system)?;
            Some(t)
        }else{None};
        let f=rows::get(ex,a.id,true).await?.ok_or_else(invalid)?;
        require(f.version==a.version && f.system_id==a.system && f.corp_id==self.owner && f.tower_id==self.parent.map(|p|p.0))?;
        let rights=Rights::load(ex,a.who,self.owner,f.alliance_id).await?;
        // Orphaned SMA ships keep their pilot owner. Inventory limits salvage
        // to that owner's hulls; an administrator cannot claim another pilot's.
        if self.recovery && !matches!(f.type_id,12237|24646) {require(rights.allows(0))?;}
        Ok((f,tower,rights))
    }
}

#[derive(Clone,Copy)]
pub(crate) struct Sma {sample:Sample, boarding:bool}
impl Sma {
    pub(crate) async fn lock(self,ex:&(impl Executor+?Sized))->Result<Facility,CallError>{
        let (f,t,r)=self.sample.lock(ex).await?;
        require(t.is_some_and(|t|powered(&t)||t.phase=="reinforced") && f.hp[2]>0. && f.phase=="online")?;
        require(r.allows(f.usage[2]) && (!self.boarding || r.allows(f.usage[0]) && r.allows(f.usage[1])))?;
        Ok(f)
    }
}
pub(crate) async fn sma(c:&Client,id:i64,boarding:bool)->Result<Option<Sma>,CallError>{
    let Some(f)=rows::get(&c.db,id,false).await? else{return Ok(None)};
    require(matches!(f.type_id,12237|24646) && f.phase=="online")?;
    Ok(Some(Sma{sample:Sample::new(c,&f,true,boarding).await?,boarding}))
}
pub(crate) async fn refit(identity:&Identity,db:&crate::db::Db,world:&World,sde:&Sde)->Result<Option<Sma>,CallError>{
    let Some(system)=identity.system_id else{return Ok(None)};
    for f in rows::system(db,system).await? {
        if f.phase!="online" || !matches!(f.type_id,12237|24646){continue;}
        match Sample::sample(*identity,db,world,sde,&f,true,false).await {
            Ok(sample)=>{
                if Rights::load(db,sample.access.who,f.corp_id,f.alliance_id).await?.allows(f.usage[2]) {
                    return Ok(Some(Sma{sample,boarding:false}));
                }
            }
            Err(CallError::User{..})=>continue,Err(e)=>return Err(e),
        }
    }
    Ok(None)
}
