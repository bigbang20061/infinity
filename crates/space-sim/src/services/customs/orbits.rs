//! Static PI orbits for planetInfoSvc.py. Only cold high-security systems
//! receive InterBus offices. No universe-wide prefill or periodic scanning.
use super::*;
use infinity_core::consts::GROUP_PLANET;
type Point=[f64;3];
const HIGH_SEC:f64=0.45;
const DEPLOY_DISTANCE:f64=250_000.0;
const ALTITUDE:f64=1_000_000.0;

#[derive(Clone,Copy)]
struct Planet {id:i64,center:Point,radius:f64}
fn planets(sde:&Sde,system:i64)->Vec<Planet>{
    sde.map.celestials(system).filter_map(|p|{
        let ty=i32::try_from(p.type_id?).ok()?;
        if p.group_id!=Some(i64::from(GROUP_PLANET)) || !sde.planetary.resources.contains_key(&ty){return None}
        let radius=f64::from(sde.celestial_radius(p));
        if !radius.is_finite() || radius<=0.0 {return None}
        Some(Planet{id:p.item_id,center:[p.x?,p.y?,p.z?],radius})
    }).collect()
}
fn obstacles(sde:&Sde,system:i64)->Vec<(Point,f64)>{
    sde.map.celestials(system).filter_map(|p|Some(([p.x?,p.y?,p.z?],f64::from(sde.celestial_radius(p))))).collect()
}
// Reserve room for the completed office even at the gantry stage. Try a
// deterministic sequence on the sphere, starting on the pilot's radial.
fn place(p:Planet,origin:Option<Point>,radius:f64,bodies:&[(Point,f64)])->Option<Point>{
    let radial=origin.map(|v|space::sub(v,p.center)).filter(|v|space::len(*v)>0.0);
    (0..128).find_map(|i|{
        let angle=(p.id.rem_euclid(360) as f64).to_radians()+2.399963229728653*i as f64;
        let z=1.0-(2*i+1) as f64/128.0;
        let r=(1.0-z*z).sqrt();
        let dir=radial.filter(|_|i==0).unwrap_or([r*angle.cos(),r*angle.sin(),z]);
        let pos=space::add(p.center,space::scale(dir,(p.radius+ALTITUDE)/space::len(dir)));
        bodies.iter().all(|(point,size)|space::dist(*point,pos)>radius+size).then_some(pos)
    })
}
fn security(sde:&Sde,id:i64)->Option<f64>{sde.map.system(id)?.security.filter(|v|v.is_finite())}
fn radius(sde:&Sde)->Result<f64,CallError>{sde.types.get(POCO).and_then(|t|t.radius).ok_or_else(invalid)}

pub(super) async fn target(c:&Client,who:Identity,system:i64,ship:i64)->Result<(i64,Point),CallError>{
    require(security(&c.sde,system).is_some_and(|v|v<HIGH_SEC))?;
    let mut sites=planets(&c.sde,system);
    let ids=sites.iter().map(|p|p.id).collect::<Vec<_>>();
    let taken=store::occupied(&c.db,&ids).await?;
    sites.retain(|p|!taken.contains(&p.id));
    let radius=radius(&c.sde)?;
    c.world.with(system,move |actor|{
        let pilot=actor.sampled_ball(ship)?;
        if pilot.char_id!=Some(who.char_id) || pilot.cloak!=0 || pilot.mode==space::MODE_WARP{return None}
        let origin=pilot.pos;
        let distance=|p:&Planet|space::dist(p.center,origin)-p.radius;
        sites.retain(|p|distance(p)<=DEPLOY_DISTANCE);
        sites.sort_by(|a,b|distance(a).total_cmp(&distance(b)).then(a.id.cmp(&b.id)));
        if sites.is_empty(){return None}
        let bodies=actor.balls().map(|b|(b.pos,f64::from(b.radius))).collect::<Vec<_>>();
        sites.into_iter().find_map(|p|Some((p.id,place(p,Some(origin),radius,&bodies)?)))
    }).await.flatten().ok_or_else(invalid)
}

pub(super) async fn seed(world:&World,system:i64)->anyhow::Result<()>{
    let sde=world.sde();
    if !security(sde,system).is_some_and(|v|v>=HIGH_SEC){return Ok(())}
    let mut sites=planets(sde,system);
    let ids=sites.iter().map(|p|p.id).collect::<Vec<_>>();
    let taken=store::occupied(world.db(),&ids).await?;
    sites.retain(|p|!taken.contains(&p.id));
    if sites.is_empty(){return Ok(())}
    let radius=radius(sde).map_err(|e|anyhow::anyhow!("office radius: {e:?}"))?;
    let mut bodies=obstacles(sde,system);
    for row in store::system(world.db(),system).await? {bodies.push(([row.x,row.y,row.z],radius));}
    sites.sort_by_key(|p|p.id);
    for p in sites {
        let pos=place(p,None,radius,&bodies).ok_or_else(||anyhow::anyhow!("no clear orbit at {}",p.id))?;
        let now=filetime_now();
        let result=world.db().transaction(|tx,_:&mut Outbox|Box::pin(async move {
            let id=dao::items::creation::positioned(tx,INTERBUS,INTERBUS_OWNER,system,pos).await?;
            require(store::insert(tx,&Office{item_id:id,owner_id:INTERBUS_OWNER,type_id:INTERBUS,system_id:system,
                planet_id:p.id,x:pos[0],y:pos[1],z:pos[2],state:ANCHORED,generation:0,updated_at:now,due:None}).await?)
        }),|v,out|async move {dispatch_world(v,out,world)}).await;
        if let Err(e)=result {
            if store::occupied(world.db(),&[p.id]).await?.is_empty(){anyhow::bail!("InterBus placement: {e:?}")}
        }
        bodies.push((pos,radius));
    }
    Ok(())
}
#[cfg(all(test,feature="tests-services"))]
mod tests;
