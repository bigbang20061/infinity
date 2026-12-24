//! invCache.py and orbitalMaterialUI.py: personal customs stock and shared
//! gantry materials. All writers hold the corresponding orbital row lock.
use super::{exchange,orbital::{Endpoint,Kind},MATERIALS,REQUIRED,STARBASE_CONFIG};
use crate::{client::Client,db::outbox::{Outbox,dispatch_client},services::planetary::surface};
use infinity_core::{consts::*,messages::planetary::INSUFFICIENT_CAPACITY};
use infinity_sde::Sde;
use infinity_service::{call::{Call,CallError,CallResult,notify_error},identity::Identity,
    items::{item_row,load_items,notify_owner_item_change,notify_owner_item_removed},values::keyval};
use infinity_storage::{Executor,dao::{characters,corporations::registry,customs::{self,Office,GANTRY,ANCHORED},
    items::{loading::{Item,ItemQuery},quantities::{self,QuantityChange},transfers},planetary::Goods}};
use marshal::Value;
use std::collections::BTreeMap;
mod movement;

/// appConst.flagSpecializedMaterialBay and SDE gantry attribute 1770.
pub(crate) const MATERIAL_FLAG:i32=151;
const MATERIAL_CAPACITY:f64=3200.;
/// Personal capacity from importExportUI.py.
const PERSONAL_CAPACITY:f64=35000.;

type ResultOf<T>=Result<T,CallError>;
pub(super) fn bad()->CallError {super::invalid()}
pub(super) fn add(goods:&mut Goods,ty:i32,q:i64)->ResultOf<()>{
    let count=goods.entry(ty).or_default();
    *count=count.checked_add(q).ok_or_else(bad)?;
    Ok(())
}
fn owner_flag(o:&Endpoint,actor:i64)->(i64,i32){
    if o.type_id==GANTRY {(o.owner_id,MATERIAL_FLAG)} else {(actor,FLAG_HANGAR)}
}
pub(crate) async fn bind(c:&Client,id:i64)->ResultOf<bool>{
    let Some(o)=Endpoint::find(c,id).await? else{return Ok(false)};
    o.view(c,Identity::from_session(&c.session)).await?;
    Ok(true)
}

/// Original rows plus final quantities. No writes occur until both inventories
/// have passed final-volume checks; a missing stack can never be auto-created.
pub(super) struct Bay {
    root:i64, owner:i64, flag:i32,
    rows:BTreeMap<i64,Item>,
    changed:BTreeMap<i64,i64>,
}
impl Bay {
    pub(super) async fn load(tx:&impl Executor,sde:&Sde,o:&Endpoint,actor:i64)->ResultOf<Self>{
        let (owner,flag)=owner_flag(o,actor);
        let mut rows=BTreeMap::new();
        for item in load_items(tx,sde,ItemQuery::OwnerLocationFlag(owner,o.item_id,flag)).await? {
            if !commodity(sde,&item){return Err(bad())}
            rows.insert(item.item_id,item);
        }
        Ok(Self{root:o.item_id,owner,flag,rows,changed:BTreeMap::new()})
    }
    pub(super) fn take(&mut self,id:i64,q:i64)->ResultOf<i32>{
        let row=self.rows.get(&id).ok_or_else(bad)?;
        let left=self.changed.entry(id).or_insert(row.quantity);
        if q<=0 || q>*left{return Err(bad())}
        *left-=q;
        Ok(row.type_id)
    }
    fn totals(&self,extra:&Goods)->ResultOf<Goods>{
        let mut total=extra.clone();
        for (&id,row) in &self.rows {
            let q=self.changed.get(&id).copied().unwrap_or(row.quantity);
            if q>0{add(&mut total,row.type_id,q)?;}
        }
        Ok(total)
    }
    fn capacity(&self)->f64 {if self.flag==MATERIAL_FLAG {MATERIAL_CAPACITY} else {PERSONAL_CAPACITY}}
    pub(super) fn check(&self,sde:&Sde,extra:&Goods)->ResultOf<()>{
        let totals=self.totals(extra)?;
        if self.flag==MATERIAL_FLAG && totals.iter().any(|(t,&q)|!MATERIALS.contains(t)||q>i64::from(REQUIRED)) {return Err(bad())}
        if surface::orbital_volume(sde,&totals)?>self.capacity(){return Err(notify_error(INSUFFICIENT_CAPACITY))}
        Ok(())
    }
    async fn viewers(&self,tx:&impl Executor)->ResultOf<Vec<i64>>{
        if self.flag==MATERIAL_FLAG {
            Ok(registry::application_managers(tx,self.owner,ROLE_DIRECTOR|ROLE_STATION_MANAGER|STARBASE_CONFIG).await?)
        }else{Ok(vec![self.owner])}
    }
    pub(super) async fn commit(mut self,tx:&impl Executor,out:&mut Outbox,sde:&Sde,extra:&Goods)->ResultOf<()>{
        let viewers=self.viewers(tx).await?;
        for (id,q) in self.changed {
            resize(tx,out,&viewers,self.rows.remove(&id).ok_or_else(bad)?,q).await?;
        }
        for (&ty,&q) in extra {insert(tx,out,sde,&viewers,self.owner,self.root,self.flag,ty,q).await?;}
        Ok(())
    }
}
fn commodity(sde:&Sde,row:&Item)->bool {
    !row.singleton && row.quantity>0 && row.binding_owner.is_none() && sde.planetary.commodities.contains_key(&row.type_id)
}
fn changed(out:&mut Outbox,viewers:&[i64],row:&Item,changes:&[(i64,Value)]){
    for &id in viewers {notify_owner_item_change(out,row,id,changes.iter().cloned());}
}
fn removed(out:&mut Outbox,viewers:&[i64],row:&Item){
    for &id in viewers {notify_owner_item_removed(out,row.clone(),id);}
}
async fn resize(tx:&impl Executor,out:&mut Outbox,viewers:&[i64],mut row:Item,q:i64)->ResultOf<()>{
    let change=QuantityChange::new(&row,(q>0).then_some(q));
    if !quantities::apply(tx,&BTreeMap::from([(row.item_id,change)])).await?{return Err(bad())}
    if q==0 {removed(out,viewers,&row)}else{
        let old=Value::Int(row.quantity);
        row.quantity=q;
        changed(out,viewers,&row,&[(IX_QUANTITY,old.clone()),(IX_STACK_SIZE,old)]);
    }
    Ok(())
}
async fn insert(tx:&impl Executor,out:&mut Outbox,sde:&Sde,viewers:&[i64],owner:i64,root:i64,flag:i32,ty:i32,q:i64)->ResultOf<i64>{
    let id=transfers::insert(tx,ty,owner,root,flag,q).await?;
    let row=super::one(tx,sde,id).await?;
    changed(out,viewers,&row,&[(IX_LOCATION_ID,Value::Int(LOCATION_JUNKYARD))]);
    Ok(id)
}
pub(super) async fn consume(tx:&impl Executor,out:&mut Outbox,sde:&Sde,o:&Office)->ResultOf<()>{
    if o.type_id!=GANTRY||o.state!=ANCHORED{return Err(bad())}
    let mut bay=Bay::load(tx,sde,&(*o).into(),o.owner_id).await?;
    let empty=Goods::new();
    if bay.totals(&empty)?!=MATERIALS.map(|t|(t,i64::from(REQUIRED))).into_iter().collect::<Goods>(){return Err(bad())}
    bay.changed=bay.rows.keys().map(|&id|(id,0)).collect();
    bay.commit(tx,out,sde,&empty).await
}

async fn view(c:&Client,call:&Call<'_>,o:Endpoint)->CallResult{
    let me=Identity::from_session(&c.session);
    o.view(c,me).await?;
    if matches!(call.method,"ListSoulBound"|"ListServiceLifeDamage"){return Ok(Value::List(vec![]))}
    if matches!(call.method,"GetItem"|"GetSelfInvItem"){
        return Ok(item_row(&super::one(&c.db,&c.sde,o.item_id).await?))
    }
    let (_,flag)=owner_flag(&o,me.char_id);
    let want=Value::Int(i64::from(flag));
    let flags=call.kwargs.get(if call.method=="ListByFlags"{"flags"}else{"flag"}).or_else(||call.args.first());
    let matches=match flags {
        None|Some(Value::None)=>true,
        Some(v) if call.method=="ListByFlags"=>v.items().ok_or_else(bad)?.contains(&want),
        Some(v)=>v==&want,
    };
    if !matches {return Ok(Value::List(vec![]))}
    let bay=Bay::load(&c.db,&c.sde,&o,me.char_id).await?;
    if call.method=="GetCapacity" {
        let used=surface::orbital_volume(&c.sde,&bay.totals(&Goods::new())?)?;
        Ok(keyval([("capacity",Value::Float(bay.capacity())),("used",Value::Float(used))]))
    } else {Ok(Value::List(bay.rows.values().map(item_row).collect()))}
}
pub(crate) async fn inventory(c:&mut Client,call:&Call<'_>,destination:i64)->Option<CallResult>{
    let dst=match Endpoint::find(c,destination).await {Ok(v)=>v,Err(e)=>return Some(Err(e))};
    let write=matches!(call.method,"Add"|"MultiAdd"|"MultiMerge"|"StackAll");
    if !write {
        let o=dst?;
        return Some(match call.method {
            "ImportExportWithPlanet"=>exchange::run(c,call,destination).await,
            "List"|"ListByFlags"|"GetItem"|"GetSelfInvItem"|"GetCapacity"|
            "ListSoulBound"|"ListServiceLifeDamage"=>view(c,call,o).await,
            _=>Err(bad()),
        })
    }
    let source=if call.method=="StackAll"{destination}else{call.args.get(1).and_then(Value::as_int).unwrap_or(0)};
    let o=if let Some(o)=dst{o}else{
        if source<=0||source==destination{return None}
        match Endpoint::find(c,source).await {Ok(v)=>v?,Err(e)=>return Some(Err(e))}
    };
    Some(movement::run(c,call,o,source,destination).await)
}
