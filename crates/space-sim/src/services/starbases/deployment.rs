//! ship.Drop and posMgr.AnchorStructure. The zero-vector client sentinel
//! carries no authority; choose the nearest moon surface, then project radially.
use super::*;
use crate::services::{combat::loaded::LoadedHolds,inventory::stacks};

pub(crate) async fn deploy(c:&mut Client,id:i64,qty:i64,behalf:Option<i64>)->Result<i64,CallError>{
    let who=Identity::from_session(&c.session);
    let system=c.session.int("solarsystemid").ok_or_else(invalid)?;
    let ship=who.ship_id.ok_or_else(invalid)?;
    require(qty==1 && behalf==Some(who.corp_id) && who.system_id==Some(system) && who.station_id.is_none())?;
    let sde=c.sde.clone();
    let world=c.world.clone();
    let ty=one(&c.db,&sde,id).await?.type_id;
    let Some(spec)=sde.starbases.deployable(ty) else{return facilities::deploy(c,id,qty,behalf).await};
    let armed=LoadedHolds::arm(&world,&[(system,ship)],invalid()).await?;
    let _guard=world.lock_ship(ship).await;
    let (mut position,radius,_)=world.starbase_position(system,ship,who.char_id,None,None).await.map_err(|_|invalid())?;
    position[0]+=radius+spec.radius+100.0;
    world.starbase_position(system,ship,who.char_id,None,Some((position,spec.radius))).await.map_err(|_|invalid())?;
    let mut holds=LoadedHolds::lock(&world,armed,invalid()).await?;
    let settlement=holds.settlement();
    holds.may_execute();
    let row=c.db.transaction(|tx,out:&mut Outbox|{
        let (sde,settlement)=(sde.clone(),settlement.clone());
        Box::pin(async move {
            authorize(tx,who,CONFIG).await?;
            let requests=bays::requests([ship,id]);
            let locks=infinity_service::items::custody::lock_items(tx,&sde,&requests,&[]).await?;
            settlement.settle_in(tx,out).await?;
            settlement.refresh_cargo_on_commit(out);
            let source=one(tx,&sde,id).await?;
            require(source.type_id==ty && source.location_id==ship && source.flag_id==FLAG_CARGO && source.owner_id==who.char_id && source.binding_owner.is_none() && source.quantity>0)?;
            let item=if source.quantity==1 {source.clone()} else {
                require(!source.singleton)?;
                let split=stacks::split_stack(tx,&sde,Some(&locks),&source,1,who.char_id,ship,FLAG_CARGO,true).await?;
                let left=one(tx,&sde,id).await?;
                bays::notify(out,&[who.char_id],Some(&source),Some(&left));
                one(tx,&sde,split).await?
            };
            require(dao::items::sovereignty::place(tx,&item,system,who.corp_id,position).await?)?;
            let item_id=item.item_id;
            let moved=one(tx,&sde,item_id).await?;
            bays::notify(out,&[who.char_id],(id==item_id).then_some(&source),Some(&moved));
            store::insert(tx,&Tower{item_id,type_id:ty,corp_id:who.corp_id,system_id:system,alliance_id:None,moon_id:None,position,phase:"free".into(),started_ms:None,due_ms:None,generation:0,version:0,settings:serde_json::to_string(&Settings::default()).map_err(db_err)?}).await?;
            snapshot(&store::get(tx,item_id,false).await?.ok_or_else(invalid)?)
        })
    },|row,out|{
        let world=&world;
        async move {dispatch_world(row,out,world)}
    }).await?;
    holds.commit(&world,&[]).await;
    let item=row.item_id;
    publish(&world,row,false).await;
    Ok(item)
}

pub(super) fn nearest(origin:[f64;3],moons:impl Iterator<Item=(i64,[f64;3],f64)>,limit:f64,offset:f64)->Result<(i64,[f64;3]),CallError>{
    let (id,center,radius,distance)=moons.map(|(id,center,radius)|(id,center,radius,space::dist(center,origin)-radius))
        .filter(|(_,_,radius,distance)|*radius>0.0 && distance.is_finite() && *distance<=limit)
        .min_by(|a,b|a.3.total_cmp(&b.3).then_with(||a.0.cmp(&b.0))).ok_or_else(invalid)?;
    require(distance+radius>0.0)?;
    Ok((id,space::add(center,space::scale(space::sub(origin,center),(radius+offset)/(distance+radius)))))
}
pub(super) async fn target(c:&Client,a:Access,spec:&Spec)->Result<(i64,[f64;3]),CallError>{
    let moons=c.sde.map.celestials(a.system).filter(|p|p.group_id==Some(i64::from(infinity_core::consts::GROUP_MOON)))
        .filter_map(|p|Some((p.item_id,[p.x?,p.y?,p.z?],f64::from(c.sde.celestial_radius(p)))));
    let result=nearest(a.position,moons,spec.proximity_range,spec.moon_anchor_distance)?;
    c.world.starbase_position(a.system,a.ship,a.who.char_id,Some(a.id),Some((result.1,spec.radius))).await.map_err(|_|invalid())?;
    Ok(result)
}
pub(super) async fn anchor(ex:&(impl Executor+?Sized),sde:&Sde,r:&mut Tower,spec:&Spec,moon:i64,position:[f64;3],now:i64)->Result<(),CallError>{
    require(r.phase=="free" && r.moon_id.is_none())?;
    store::placement(ex,r.system_id).await?;
    for other in store::system(ex,r.system_id).await?.iter().filter(|t|t.moon_id.is_some()) {
        let other_radius=sde.starbases.deployable(other.type_id).ok_or_else(invalid)?.shield_radius;
        require(other.moon_id!=Some(moon) && space::dist(position,other.position)>spec.max_structure_distance.max(spec.shield_radius+other_radius))?;
    }
    let item=one(ex,sde,r.item_id).await?;
    require(item.type_id==r.type_id && item.owner_id==r.corp_id && item.location_id==r.system_id && item.singleton)?;
    require(dao::items::sovereignty::place(ex,&item,r.system_id,r.corp_id,position).await?)?;
    r.moon_id=Some(moon);r.position=position;
    transition(r,"anchoring",Some(now),Some(now+spec.anchoring_ms));
    Ok(())
}
