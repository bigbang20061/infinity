//! Ordered commandStream.py edits. References resolve only after their definition;
//! item sequence reservations, locked CC cargo, skills and wallet share the caller's
//! transaction. Removing the command center is exclusively an abandonment operation.
use super::*;
use infinity_core::isk::IskAmount;
use infinity_service::skills::SkillSnapshot;
use topology::{edge,MAX_LEVEL};
use wire::{number,positive,ty};
/// clientColony.py temporary categories.
pub(super) const PIN:i64=1;
const ROUTE:i64=2;
/// SDE Command Center Upgrades.
const UPGRADES:i32=2505;
/// commandStream.py command codes.
const CREATE:i64=1;
const REMOVE:i64=2;
const LINK:i64=3;
const UNLINK:i64=4;
const LINK_LEVEL:i64=5;
const ROUTE_ADD:i64=6;
const ROUTE_REMOVE:i64=7;
const SCHEMATIC:i64=8;
const UPGRADE:i64=9;
const ADD_HEAD:i64=10;
const KILL_HEAD:i64=11;
const MOVE_HEAD:i64=12;
const PROGRAM:i64=13;

pub(super) fn temporary(v:&Value,class:i64)->ResultOf<i64>{
    let Value::Tuple(values)=v else{return Err(invalid())};
    let [tag,seq]=values.as_slice() else{return Err(invalid())};
    if number(tag)?!=class{return Err(invalid())}
    positive(seq)
}
#[derive(Default)]
struct Aliases{
    ids:BTreeMap<(i64,i64),i64>,
    cc:Option<(i64,i64)>,
    generated:BTreeSet<i64>,
}
impl Aliases{
    fn define(&mut self,v:&Value,class:i64,id:i64)->ResultOf<()>{
        if self.ids.insert((class,temporary(v,class)?),id).is_some(){return Err(invalid())}
        self.generated.insert(id);
        Ok(())
    }
    fn get(&self,v:&Value,class:i64)->ResultOf<i64>{
        if matches!(v,Value::Tuple(_)){return self.ids.get(&(class,temporary(v,class)?)).copied().ok_or_else(invalid)}
        let id=positive(v)?;
        if let Some((_, pin)) = self.cc.filter(|(item, _)| class == PIN && *item == id) { return Ok(pin); }
        if self.generated.contains(&id){return Err(invalid())}
        Ok(id)
    }
    fn pin(&self,v:&Value)->ResultOf<i64>{self.get(v,PIN)}
}
pub(super) fn head_id(v:&Value)->ResultOf<i32>{
    let id=i32::try_from(number(v)?).map_err(|_|invalid())?;
    if !(0..ecu::HEADS).contains(&id){return Err(refuse(MSG_CANNOT_PLACE_HEAD_LIMIT_REACHED))}
    Ok(id)
}
fn operation(v:&Value)->ResultOf<(i64,&[Value])>{
    let Value::Tuple(pair)=v else{return Err(invalid())};
    let [code,Value::Tuple(args)]=pair.as_slice() else{return Err(invalid())};
    Ok((number(code)?,args.as_slice()))
}
pub(super) fn deployment_item(sde:&Sde,stream:&Value)->ResultOf<i64>{
    let first=wire::seq(stream)?.first().ok_or_else(invalid)?;
    let (CREATE,[item,t,_,_])=operation(first)? else{return Err(invalid())};
    if !sde.planetary.pins.get(&ty(t)?).is_some_and(|p|p.group_id==pi::GROUP_COMMAND_CENTER){
        return Err(refuse(MSG_CANNOT_BUILD_MULTIPLE_COMMAND_PINS))
    }
    positive(item)
}
pub(super) fn locks(sde:&Sde,stream:&Value)->ResultOf<(bool,bool)>{
    let (mut ship,mut market)=(false,false);
    for v in wire::seq(stream)?{
        match operation(v)?{
            (CREATE,[_,t,_,_])=>{
                if sde.planetary.pins.get(&ty(t)?).is_some_and(|p|p.group_id==pi::GROUP_COMMAND_CENTER){ship=true}else{market=true}
            }
            (UPGRADE,_)=>market=true,
            _=>{}
        }
    }
    Ok((ship,market))
}
fn requirements(sde:&Sde,skills:&SkillSnapshot,t:i32)->ResultOf<()>{
    let mut missing=Vec::new();
    for (id,level) in dogma::ATTR_REQUIRED_SKILLS.into_iter().zip(dogma::ATTR_REQUIRED_SKILL_LEVELS){
        if let Some(skill)=sde.types.attribute(t,id){
            let required=sde.types.attribute(t,level).unwrap_or(1.0) as i32;
            if skills.level(skill as i32)<required{
                let name=sde.types.get(skill as i32).and_then(|v|v.name.clone()).ok_or_else(invalid)?;
                missing.push((name,required));
            }
        }
    }
    if !missing.is_empty(){
        let name=sde.types.get(t).and_then(|v|v.name.as_deref()).ok_or_else(invalid)?;
        return Err(user_error(MSG_CANNOT_PLACE_PIN_NOT_ENOUGH_SKILL,vec![
            ("requiredSkills".into(),Value::unicode(infinity_core::messages::fitting::required_skills(&missing))),
            ("itemName".into(),Value::unicode(name)),
        ]))
    }
    Ok(())
}
fn clear_source(n:&mut Network,id:i64){n.routes.retain(|_,r|r.path.first()!=Some(&id));}
fn set_recipe(sde:&Sde,n:&mut Network,id:i64,recipe:i32)->ResultOf<()>{
    let r=sde.planetary.schematics.get(&recipe).ok_or_else(||refuse(MSG_INVALID_SCHEMATIC))?;
    let p=pin_mut(n,id)?;
    if !r.pins.contains(&p.type_id){return Err(refuse(MSG_CANNOT_ASSIGN_SCHEMATIC_TO_PIN_TYPE))}
    p.schematic_id=Some(recipe);
    p.active=false;
    p.contents.retain(|t,q|if let Some(max)=r.inputs.get(t){*q=(*q).min(*max);true}else{false});
    clear_source(n,id);
    n.routes.retain(|_,route|route.path.last()!=Some(&id)||r.inputs.contains_key(&route.commodity_type_id));
    simulation::stimulate(sde,n,id)
}
fn edit_head(sde:&Sde,n:&mut Network,planet:Planet,id:i64,op:i64,h:i32,coords:&[Value])->ResultOf<()> {
    let p=pin_mut(n,id)?;
    if kind(sde,p)?!=pi::GROUP_ECU{return Err(refuse(MSG_PIN_DOES_NOT_HAVE_HEADS))}
    if p.active{return Err(notify_error(NOT_READY))}
    match (op,coords){
        (KILL_HEAD,[])=>{p.heads.remove(&h).ok_or_else(||refuse(MSG_CANNOT_REMOVE_HEAD_NOT_PRESENT))?;}
        (ADD_HEAD|MOVE_HEAD,[lat,lon])=>{
            if op==ADD_HEAD&&p.heads.contains_key(&h){return Err(refuse(MSG_CANNOT_ADD_HEAD_ALREADY_EXISTS))}
            if op==MOVE_HEAD&&!p.heads.contains_key(&h){return Err(refuse(MSG_CANNOT_MOVE_HEAD_NOT_PRESENT))}
            let point=wire::point(lat,lon)?;
            ecu::check_head(sde,p,point,planet)?;
            p.heads.insert(h,point);
        }
        _=>return Err(invalid()),
    }
    let t=p.type_id;
    topology::budget(sde,n,planet,t)
}

pub(super) async fn apply(tx:&impl Executor,out:&mut Outbox,sde:&Sde,me:Identity,planet:Planet,n:&mut Network,stream:&Value)->ResultOf<()>{
    let Value::List(rows)=stream else{return Err(invalid())};
    let skills=infinity_service::skills::snapshot_at(tx,sde,n.owner,n.time).await?;
    let mut aliases=Aliases::default();
    let count=rows.iter().try_fold(0_i64,|a,row|->ResultOf<i64>{Ok(a+i64::from(matches!(operation(row)?.0,CREATE|ROUTE_ADD|PROGRAM)))})?;
    let mut ids=if count==0{Vec::new()}else{infinity_storage::dao::items::npc_loot::reserve_ids(tx,count).await?}.into_iter();
    let mut cost=IskAmount::from_cents(0).ok_or_else(invalid)?;
    for row in rows{
        let (op,args)=operation(row)?;
        if n.pins.is_empty()&&op!=CREATE{return Err(refuse(MSG_CANNOT_MANAGE_PLANET_WITHOUT_COMMAND_CENTER))}
        match (op,args){
            (CREATE,[reference,t,lat,lon])=>{
                let type_id=ty(t)?;
                let point=wire::point(lat,lon)?;
                let def=sde.planetary.pins.get(&type_id).ok_or_else(||refuse(MSG_INVALID_PIN_TYPE))?;
                if def.planet_type_id!=planet.ty{return Err(refuse(MSG_CANNOT_CREATE_PIN_WRONG_PLANET_TYPE))}
                requirements(sde,&skills,type_id)?;
                let pin_id=ids.next().ok_or_else(invalid)?;
                let is_cc=def.group_id==pi::GROUP_COMMAND_CENTER;
                if is_cc{
                    if !n.pins.is_empty(){return Err(refuse(MSG_CANNOT_BUILD_MULTIPLE_COMMAND_PINS))}
                    let item=positive(reference)?;
                    economy::deploy(tx,out,sde,me,planet,&skills,item,type_id).await?;
                    aliases.cc=Some((item,pin_id));
                    aliases.generated.insert(pin_id);
                }else{
                    if n.pins.is_empty(){return Err(refuse(MSG_CANNOT_MANAGE_PLANET_WITHOUT_COMMAND_CENTER))}
                    aliases.define(reference,PIN,pin_id)?;
                    cost=cost.checked_add(IskAmount::from_isk(def.base_price)?).ok_or_else(invalid)?;
                }
                n.pins.insert(pin_id,Pin{pin_id,type_id,point,is_cc,..Default::default()});
                topology::budget(sde,n,planet,type_id)?;
            }
            (REMOVE,[v])=>{
                let id=aliases.pin(v)?;
                if pin(n,id)?.is_cc{return Err(refuse(MSG_CANNOT_MODIFY_ABANDONED_COLONY))}
                n.pins.remove(&id);
                n.links.retain(|&(a,b),_|a!=id&&b!=id);
                n.routes.retain(|_,r|!r.path.contains(&id));
            }
            (LINK|LINK_LEVEL,[a,b,k])=>{
                let (a,b,k)=(aliases.pin(a)?,aliases.pin(b)?,number(k)?);
                pin(n,a)?; pin(n,b)?;
                if a==b{return Err(refuse(MSG_CANNOT_LINK_PINS_TO_THEMSELVES))}
                if !(0..=MAX_LEVEL).contains(&k){return Err(type_error(MSG_CANNOT_UPGRADE_LINK_ALREADY_MAXED,pi::TYPE_LINK))}
                let previous=n.links.insert(edge(a,b),k);
                if op==LINK&&previous.is_some(){return Err(refuse(MSG_LINK_ALREADY_EXISTS))}
                if op==LINK_LEVEL&&previous.is_none(){return Err(refuse(MSG_LINK_DOES_NOT_EXIST))}
                topology::budget(sde,n,planet,pi::TYPE_LINK)?;
                topology::routes(sde,n)?;
            }
            (UNLINK,[a,b])=>{
                let key=edge(aliases.pin(a)?,aliases.pin(b)?);
                n.links.remove(&key).ok_or_else(||refuse(MSG_LINK_DOES_NOT_EXIST))?;
                n.routes.retain(|_,r|!r.path.windows(2).any(|w|edge(w[0],w[1])==key));
            }
            (ROUTE_ADD,[v,points,t,q])=>{
                let route_id=ids.next().ok_or_else(invalid)?;
                aliases.define(v,ROUTE,route_id)?;
                let path=wire::seq(points)?.iter().map(|v|aliases.pin(v)).collect::<Result<Vec<_>,_>>()?;
                let quantity=positive(q).map_err(|_|refuse(MSG_CREATE_ROUTE_WITHOUT_COMMODITIES))?;
                let source=path.first().copied().ok_or_else(||refuse(MSG_CREATE_ROUTE_TOO_SHORT))?;
                n.routes.insert(route_id,Route{route_id,path,commodity_type_id:ty(t)?,quantity});
                topology::routes(sde,n)?;
                if storage(sde,pin(n,source)?){simulation::stimulate(sde,n,source)?;}
            }
            (ROUTE_REMOVE,[v])=>{n.routes.remove(&aliases.get(v,ROUTE)?).ok_or_else(||refuse(MSG_ROUTE_DOES_NOT_EXIST))?;}
            (SCHEMATIC,[v,r])=>set_recipe(sde,n,aliases.pin(v)?,ty(r)?)?,
            (UPGRADE,[v,k])=>{
                let level=positive(k)?;
                if !pin(n,aliases.pin(v)?)?.is_cc||level<=n.level{return Err(invalid())}
                let price=topology::cost(level)?-topology::cost(n.level)?;
                let current=skills.level(UPGRADES);
                if i64::from(current)<level{return Err(user_error(MSG_CANT_UPGRADE_COMMAND_CENTER_SKILL_REQUIRED,vec![("skillName".into(),typed(UPGRADES)),("currentLevel".into(),int(current)),("requestedLevel".into(),Value::Int(level))]))}
                cost=cost.checked_add(IskAmount::from_whole_isk(i128::from(price)).ok_or_else(invalid)?).ok_or_else(invalid)?;
                n.level=level;
            }
            (ADD_HEAD|MOVE_HEAD|KILL_HEAD,[v,h,coords @ ..])=>edit_head(sde,n,planet,aliases.pin(v)?,op,head_id(h)?,coords)?,
            (PROGRAM,[v,t,r])=>{
                let id=aliases.pin(v)?;
                let p=pin(n,id)?;
                if kind(sde,p)?!=pi::GROUP_ECU{return Err(refuse(MSG_PIN_DOES_NOT_HAVE_HEADS))}
                if let Some(g) = p.program.filter(|g| g.expiry_time > n.time && g.install_time.saturating_add(FILETIME_MINUTE) > n.time) {
                    return Err(user_error(MSG_CANT_INSTALL_PROGRAM_NEEDS_COOLDOWN,vec![("ecu".into(),typed(p.type_id)),("timeDiff".into(),Value::Int(g.install_time+FILETIME_MINUTE-n.time))]))
                }
                let program_id=ids.next().ok_or_else(invalid)?;
                let program=if matches!(t,Value::None){None}else{
                    let mut g=survey::program(tx,sde,me,planet,&skills,n,p,ty(t)?,wire::real(r)?).await?;
                    g.program_id=program_id;
                    Some(g)
                };
                let now=n.time;
                let p=pin_mut(n,id)?;
                p.program=program;
                p.active=program.is_some();
                p.last_run_time=program.map(|_|now);
                if program.is_none(){clear_source(n,id);}
            }
            _=>return Err(invalid()),
        }
    }
    if n.pins.is_empty(){return Err(refuse(MSG_CANNOT_MANAGE_PLANET_WITHOUT_COMMAND_CENTER))}
    topology::routes(sde,n)?;
    economy::construction(tx,out,n,cost).await
}
