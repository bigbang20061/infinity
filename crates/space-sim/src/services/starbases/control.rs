//! POS control requests (playerOwned.py, playerOwnedTargetMgr.py). Session
//! authority and evaluated skills remain live in the system actor. This path
//! conveys no inventory rights; even a controller uses the configured bay ACL.
use super::*;
use crate::services::combat::targeting_charges::compatible_charge;
use infinity_core::consts::FLAG_HI_SLOT_FIRST;
use store::facilities::Facility;

/// appConst.corpRoleInfrastructureTacticalOfficer.
pub(crate) const OPERATOR:i64=1<<57;
/// SDE ammoCapacity, distinct from the ordinary (reserve) capacity.
const AMMO_CAPACITY:i32=771;
/// Released structure default effects in SDE 3653293.
pub(crate) const LAUNCH:i32=569;
const PROJECTILE:i32=1086;
const CRYSTAL:i32=1199;

pub(crate) fn payload(charge:i32,sde:&Sde,multiplier:f64)->Option<[f64;4]>{
    let ammo=sde.types.get(charge)?;
    Some(crate::services::combat::ATTR_DAMAGE.map(|attr|ammo.attribute(attr).unwrap_or_default()*multiplier))
}

pub(crate) fn effect(sde:&Sde,ty:i32)->Option<i32>{
    if !facilities::released(sde,ty){return None;}
    let default=sde.types.effects(ty).iter().find(|e|e.is_default)?.effect_id;
    is_effect(default).then_some(default)
}

pub(crate) fn is_effect(id:i32)->bool {
    matches!(id,LAUNCH|PROJECTILE|CRYSTAL)
}

#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) struct Operator {
    pub character:i64, pub ship:i64, pub session:i64, pub corp:i64,
}
impl Operator {
    pub(crate) fn current(c:&Client)->Result<(i64,Self),CallError>{
        let who=Identity::from_session(&c.session);
        let system=c.session.int("solarsystemid").ok_or_else(invalid)?;
        require(who.station_id.is_none() && who.system_id==Some(system) && who.char_id>0)?;
        Ok((system,Self{character:who.char_id,ship:who.ship_id.ok_or_else(invalid)?,session:c.session.sid,corp:who.corp_id}))
    }
}

pub(super) async fn lease(c:&Client,id:i64,assume:bool)->CallResult {
    let (system,pilot)=Operator::current(c)?;
    let f=store::facilities::get(&c.db,id,false).await?.ok_or_else(invalid)?;
    require(f.system_id==system && f.corp_id==pilot.corp)?;
    if assume {
        let authority=corporation::load(&c.db,pilot.character).await?.ok_or_else(invalid)?;
        require(authority.live && authority.corporation==pilot.corp && authority.roles[0]&OPERATOR!=0)?;
    }
    let _gate=c.world.lock_condition_snapshot(system).await.map_err(db_err)?;
    let rows=if assume {
        checkpoint(c,system,id,false).await?;
        crate::services::dogma::dogma_im::batteries::rows(c,system,id,pilot).await?
    }else{vec![]};
    c.world.with(system,move|s|{
        let result=s.battery_lease(pilot,id,f.version,assume)?;
        if assume {s.prime_battery(pilot,id,rows);}
        Some(result)
    }).await.flatten().ok_or_else(invalid)
}

pub(crate) async fn target(c:&Client,call:&Call<'_>)->CallResult {
    let (system,pilot)=Operator::current(c)?;
    let [Value::Int(id),Value::Int(tid)]=call.args else{return Err(invalid())};
    let (id,tid,add)=(*id,*tid,call.method=="AddTargetOBO");
    require(call.bound)?;
    c.world.with(system,move|s|s.battery_target(pilot,id,tid,add)).await.flatten().ok_or_else(invalid)
}

/// One physical active stack; crystals use a single unit and store spares in flag None.
pub(super) fn magazine<'a>(sde:&Sde,f:&Facility,items:&'a [Item])->Result<Option<&'a Item>,CallError>{
    let ty=sde.types.get(f.type_id).ok_or_else(invalid)?;
    let crystal=effect(sde,f.type_id).ok_or_else(invalid)?==CRYSTAL;
    let mut loaded=None;
    let mut reserve=0.;
    for i in items {
        require(i.location_id==f.item_id && i.owner_id==f.corp_id && i.quantity>0 && !i.singleton
            && i.binding_owner.is_none() && compatible_charge(sde,f.type_id,i.type_id))?;
        let volume=infinity_service::item_volume::item_volume(sde,i.type_id,false,i.quantity,None)?;
        require(volume.is_finite() && volume>0.)?;
        match i.flag_id {
            FLAG_HI_SLOT_FIRST=>{
                require(loaded.replace(i).is_none() && (!crystal || i.quantity==1)
                    && ty.attribute(AMMO_CAPACITY).is_some_and(|limit|volume<=limit))?;
            }
            0 if crystal=>reserve+=volume,
            _=>return Err(invalid()),
        }
    }
    require(reserve==0. || ty.capacity.is_some_and(|limit|reserve<=limit))?;
    Ok(loaded)
}

/// Caller holds the same snapshot gate as LoadedHolds. Activation and
/// physical moves serialize here; running cycles are actor-only. A listing
/// can checkpoint an earlier prefix while the next cycle runs.
pub(crate) async fn checkpoint(c:&Client,system:i64,id:i64,writing:bool)->Result<(),CallError>{
    let updates=c.world.with(system,move|s|{
        (!writing || !s.battery_running(id)).then(||s.battery_debits(Some(id)))
    }).await.flatten().ok_or_else(invalid)?;
    if !updates.is_empty(){
        store::control::settle(&c.db,&updates).await?;
        c.world.with(system,move|s|s.ack_battery_debits(&updates)).await.ok_or_else(invalid)?;
    }
    Ok(())
}

pub(crate) async fn loaded(c:&Client,system:i64,id:i64)->Result<Option<Item>,CallError>{
    let f=store::facilities::get(&c.db,id,false).await?.ok_or_else(invalid)?;
    require(f.system_id==system)?;
    let items=load_items(&c.db,&c.sde,ItemQuery::Location(id)).await?;
    Ok(magazine(&c.sde,&f,&items)?.cloned())
}

pub(crate) async fn activate(c:&Client,id:i64,effect:i32,target:Option<i64>,repeat:i64)->CallResult {
    let (system,pilot)=Operator::current(c)?;
    let _gate=c.world.lock_condition_snapshot(system).await.map_err(db_err)?;
    let Some(target)=target else {
        return c.world.with(system,move|s|s.battery_stop(pilot,id,effect)).await.flatten().ok_or_else(invalid);
    };
    require(repeat>=0 && c.world.with(system,move|s|s.controls_battery(pilot,id)).await==Some(true))?;
    checkpoint(c,system,id,true).await?;
    let item=loaded(c,system,id).await?.ok_or_else(invalid)?;
    c.world.with(system,move|s|s.battery_start(pilot,id,effect,target,repeat,item)).await.flatten().ok_or_else(invalid)
}
