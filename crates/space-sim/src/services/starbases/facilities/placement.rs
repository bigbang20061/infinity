//! Drop, AnchorStructure and bound dogma effects. The parent is always
//! selected by server geometry, never by a client-supplied tower ID.
use super::*;
use infinity_core::consts::dogma::{ATTR_CPU,ATTR_POWER};
use deadlines::change;

fn attr(sde:&Sde,ty:i32,id:i32)->Result<f64,CallError>{
    sde.types.get(ty).and_then(|t|t.attribute(id)).filter(|n|n.is_finite() && *n>=0.).ok_or_else(invalid)
}
fn delay(sde:&Sde,ty:i32,id:i32)->Result<Option<i64>,CallError>{
    let n=attr(sde,ty,id)?;
    require(n>0. && n.fract()==0. && n<=f64::from(i32::MAX))?;
    Ok(Some(n as i64))
}
fn security(sde:&Sde,system:i64,ty:i32)->Result<(),CallError>{
    let n=sde.map.system(system).and_then(|s|s.security).ok_or_else(invalid)?;
    require(n.is_finite() && (ty!=24646 || n<=0.4))
}
pub(super) fn fits(d:f64,r:f64,shield:f64,max:f64,outside:Option<f64>)->bool {
    d.is_finite() && d>=0. && d<=max && match outside {
        None=>d+r<=shield,
        Some(gap)=>d>=shield+gap,
    }
}
fn parent(sde:&Sde,ty:i32,origin:[f64;3],target:[f64;3],list:Vec<Tower>,owner:i64)->Result<Tower,CallError>{
    let r=radius(sde,ty)?;
    let group=sde.types.get(ty).and_then(|t|t.group_id).ok_or_else(invalid)?;
    let outside=if matches!(group,363|471|444){None}else{Some(attr(sde,ty,1165)?)};
    list.into_iter().filter(|t|t.corp_id==owner && powered(t)).filter_map(|t|{
        let spec=sde.starbases.deployable(t.type_id)?;
        let d=space::dist(t.position,target);
        (space::dist(origin,t.position)<=spec.max_structure_distance+spec.radius+r &&
         fits(d,r,spec.shield_radius,spec.max_structure_distance,outside)).then_some((t,d))
    }).min_by(|a,b|a.1.total_cmp(&b.1).then_with(||a.0.item_id.cmp(&b.0.item_id))).map(|(t,_)|t).ok_or_else(invalid)
}
async fn clear(ex:&(impl Executor+?Sized),sde:&Sde,system:i64,id:i64,p:[f64;3],r:f64)->Result<(),CallError>{
    store::placement(ex,system).await?;
    for f in rows::system(ex,system).await? {
        if f.item_id!=id {require(space::dist(f.position,p)>=radius(sde,f.type_id)?+r)?;}
    }
    for t in store::system(ex,system).await? {
        let spec=sde.starbases.deployable(t.type_id).ok_or_else(invalid)?;
        require(space::dist(t.position,p)>=spec.radius+r)?;
    }
    Ok(())
}

pub(crate) async fn deploy(c:&mut Client,id:i64,qty:i64,behalf:Option<i64>)->Result<i64,CallError>{
    let who=Identity::from_session(&c.session);
    let system=c.session.int("solarsystemid").ok_or_else(invalid)?;
    let ship=who.ship_id.ok_or_else(invalid)?;
    let owner=behalf.filter(|n|*n>0).ok_or_else(invalid)?;
    require(qty==1 && who.system_id==Some(system) && who.station_id.is_none())?;
    let sde=c.sde.clone();let world=c.world.clone();
    let ty=one(&c.db,&sde,id).await?.type_id;
    let r=radius(&sde,ty)?;
    security(&sde,system,ty)?;
    let armed=LoadedHolds::arm(&world,&[(system,ship)],invalid()).await?;
    let _guard=world.lock_ship(ship).await;
    let (mut p,size,_)=world.starbase_position(system,ship,who.char_id,None,None).await.map_err(|_|invalid())?;
    p[0]+=size+r+100.;
    world.starbase_position(system,ship,who.char_id,None,Some((p,r))).await.map_err(|_|invalid())?;
    let mut holds=LoadedHolds::lock(&world,armed,invalid()).await?;
    let settlement=holds.settlement();holds.may_execute();
    let row=c.db.transaction(|tx,out:&mut Outbox|{
        let (sde,settlement)=(sde.clone(),settlement.clone());
        Box::pin(async move {
            pilot(tx,who,owner).await?;
            let tower=store::system(tx,system).await?.into_iter().filter(|t|t.corp_id==owner && powered(t))
                .filter_map(|t|{
                    let spec=sde.starbases.deployable(t.type_id)?;
                    let d=space::dist(t.position,p);
                    (d<=spec.max_structure_distance+spec.radius+r).then_some((t.item_id,d))
                }).min_by(|a,b|a.1.total_cmp(&b.1));
            if let Some((tower,_))=tower {
                let t=store::get(tx,tower,true).await?.ok_or_else(invalid)?;
                require(t.corp_id==owner && powered(&t) && Rights::load(tx,who,owner,t.alliance_id).await?.allows(Settings::load(&t)?.flags[0]))?;
            }else{require(Rights::load(tx,who,owner,None).await?.allows(0))?;}
            clear(tx,&sde,system,id,p,r).await?;
            let locks=infinity_service::items::custody::lock_items(tx,&sde,&bays::requests([ship,id]),&[]).await?;
            settlement.settle_in(tx,out).await?;settlement.refresh_cargo_on_commit(out);
            let source=one(tx,&sde,id).await?;
            require(source.type_id==ty && source.location_id==ship && source.flag_id==FLAG_CARGO && source.owner_id==who.char_id && source.binding_owner.is_none() && source.quantity>0)?;
            let item=if source.quantity==1 {source.clone()} else {
                require(!source.singleton)?;
                let split=stacks::split_stack(tx,&sde,Some(&locks),&source,1,who.char_id,ship,FLAG_CARGO,true).await?;
                bays::notify(out,&[who.char_id],Some(&source),Some(&one(tx,&sde,id).await?));
                one(tx,&sde,split).await?
            };
            require(dao::items::sovereignty::place(tx,&item,system,owner,p).await?)?;
            let moved=one(tx,&sde,item.item_id).await?;
            bays::notify(out,&[who.char_id],(id==item.item_id).then_some(&source),Some(&moved));
            rows::insert(tx,&moved,p).await?;
            rows::get(tx,item.item_id,false).await?.ok_or_else(invalid)
        })
    },|row,out|async move {dispatch_world(row,out,&world)}).await?;
    holds.commit(&c.world,&[]).await;
    let id=row.item_id;publish(&c.world,row).await;Ok(id)
}

pub(super) fn point(args:&[Value],origin:[f64;3])->Result<[f64;3],CallError>{
    let [Value::Tuple(coords)]=args else{return Err(invalid())};
    require(coords.len()==3)?;
    let mut p=[0.;3];
    for (n,v) in p.iter_mut().zip(coords) {
        *n=match v {Value::Int(x)=>*x as f64,Value::Float(x) if x.is_finite()=>*x,_=>return Err(invalid())};
    }
    Ok(if p==[0.;3]{origin}else{p})
}
pub(crate) async fn anchor(c:&Client,id:i64,args:&[Value])->CallResult {
    let f=rows::get(&c.db,id,false).await?.ok_or_else(invalid)?;
    let sample=Sample::new(c,&f,false,false).await?;
    let a=sample.access;
    let p=point(args,a.position)?;
    let r=radius(&c.sde,f.type_id)?;
    security(&c.sde,a.system,f.type_id)?;
    c.world.starbase_position(a.system,a.ship,a.who.char_id,Some(id),Some((p,r))).await.map_err(|_|invalid())?;
    let sde=c.sde.clone();let world=c.world.clone();
    let ty=f.type_id;
    let row=c.db.transaction(|tx,_:&mut Outbox|{
        let sde=sde.clone();
        Box::pin(async move {
            pilot(tx,a.who,sample.owner).await?;
            let t=parent(&sde,ty,a.position,p,store::system(tx,a.system).await?,sample.owner)?;
            let current=store::get(tx,t.item_id,true).await?.ok_or_else(invalid)?;
            require(current.version==t.version && powered(&current))?;
            let mut child=rows::get(tx,id,true).await?.ok_or_else(invalid)?;
            require(child.version==a.version && child.phase=="free" && child.tower_id.is_none() && child.hp[2]>0.)?;
            let rights=Rights::load(tx,a.who,child.corp_id,current.alliance_id).await?;
            require(rights.allows(Settings::load(&current)?.flags[0]))?;
            clear(tx,&sde,a.system,id,p,r).await?;
            let item=one(tx,&sde,id).await?;
            require(item.owner_id==child.corp_id && item.location_id==a.system && item.singleton && item.type_id==child.type_id)?;
            require(dao::items::sovereignty::place(tx,&item,a.system,child.corp_id,p).await?)?;
            child.tower_id=Some(t.item_id);child.position=p;
            change(tx,&mut child,"anchoring",delay(&sde,item.type_id,556)?).await?;
            Ok::<_,CallError>(child)
        })
    },|row,out|async move {dispatch_world(row,out,&world)}).await?;
    publish(&c.world,row).await;Ok(Value::None)
}

pub(super) fn reserve(sde:&Sde,limit:[f64;2],children:&[Facility],id:i64)->Result<(),CallError>{
    let mut used=[0.;2];
    for f in children.iter().filter(|f|f.item_id==id || matches!(f.phase.as_str(),"onlining"|"online")) {
        for (i,key) in [ATTR_POWER,ATTR_CPU].into_iter().enumerate(){
            used[i]+=attr(sde,f.type_id,key)?;
            require(used[i]<=limit[i])?;
        }
    }
    require(children.iter().any(|f|f.item_id==id))
}
pub(crate) async fn dogma(c:&mut Client,call:&Call<'_>)->Option<CallResult>{
    let [Value::Int(id),Value::Int(effect),..]=call.args else{return None};
    if !matches!(*effect,901|1022|1023){return None;}
    let f=match rows::get(&c.db,*id,false).await {Ok(f)=>f?,Err(e)=>return Some(Err(e.into()))};
    let op=match (call.method,*effect,call.args.len(),call.bound){
        ("Activate",1023,2,true)=>1,("Activate",901,2,true)=>2,("Deactivate",901,2,true)=>3,
        _=>return Some(Err(invalid())),
    };
    Some(execute(c,f,op).await)
}
async fn execute(c:&Client,f:Facility,op:usize)->CallResult {
    let sample=Sample::new(c,&f,false,false).await?;
    let sde=c.sde.clone();let world=c.world.clone();
    let row=c.db.transaction(|tx,_:&mut Outbox|{
        let sde=sde.clone();
        Box::pin(async move {
            let (mut f,t,rights)=sample.lock(tx).await?;
            let ty=f.type_id;
            let level=t.as_ref().map(Settings::load).transpose()?.map_or(0,|s|s.flags[op]);
            require(rights.allows(level))?;
            match op {
                1=>{
                    require(f.phase=="anchored" && dao::items::loading::load_items(tx,ItemQuery::Location(f.item_id)).await?.is_empty())?;
                    change(tx,&mut f,"unanchoring",delay(&sde,ty,676)?).await?;
                }
                2=>{
                    let tower=t.ok_or_else(invalid)?;
                    require(powered(&tower) && f.phase=="anchored" && f.hp[2]>0.)?;
                    let spec=sde.starbases.deployable(tower.type_id).ok_or_else(invalid)?;
                    let children=rows::children(tx,tower.item_id).await?;
                    reserve(&sde,[spec.power_output,spec.cpu_output],&children,f.item_id)?;
                    change(tx,&mut f,"onlining",delay(&sde,ty,677)?).await?;
                }
                _=>{
                    require(matches!(f.phase.as_str(),"onlining"|"online"))?;
                    change(tx,&mut f,"anchored",None).await?;
                }
            }
            Ok::<_,CallError>(f)
        })
    },|row,out|async move {dispatch_world(row,out,&world)}).await?;
    publish(&c.world,row).await;Ok(Value::None)
}
