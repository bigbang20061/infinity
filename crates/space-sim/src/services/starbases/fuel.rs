//! Hourly billing, including late settlement at current sovereignty. As in
//! moonmining.py, round each individual line up before scaling by periods.
use super::*;
use std::collections::BTreeMap;
use dao::items::quantities::{self,QuantityChange};
use serde_json::json;

pub(super) fn discount(owner:Option<i64>,claim:Option<i64>)->f64 {
    if owner.is_some_and(|id|id>0) && owner==claim {0.75} else {1.0}
}
pub(super) async fn factor(ex:&(impl Executor+?Sized),r:&Tower)->Result<f64,CallError>{
    let owner=dao::sovereignty::systems::read(ex,r.system_id).await?.and_then(|s|s.alliance_id);
    Ok(discount(r.alliance_id,owner))
}
pub(super) fn units(qty:i32,factor:f64)->i64{(f64::from(qty)*factor).ceil() as i64}

/// Apply before both counting and planning so anomalous stacks can never
/// satisfy a bill or be consumed in place of an eligible stack.
pub(super) fn usable(item:&Item,r:&Tower)->bool {
    item.owner_id==r.corp_id && item.location_id==r.item_id && item.quantity>0
        && !item.singleton && item.binding_owner.is_none() && item.custom_info.is_none()
}

struct Bill {cost:BTreeMap<i32,i64>,stock:BTreeMap<i32,i64>}
impl Bill {
    fn cycles(&self)->i64 {
        self.cost.iter().map(|(id,n)|self.stock.get(id).copied().unwrap_or_default()/n).min().unwrap_or_default()
    }
    fn load(sde:&Sde,r:&Tower,spec:&Spec,items:&[Item],factor:f64)->Result<Self,CallError>{
        let system=sde.map.system(r.system_id).ok_or_else(invalid)?;
        let security=system.security.filter(|v|v.is_finite()).ok_or_else(invalid)?;
        let mut cost=BTreeMap::new();
        for res in spec.fuel(security,system.faction_id) {
            require(res.quantity>0 && res.purpose==1)?;
            *cost.entry(res.type_id).or_default()+=units(res.quantity,factor);
        }
        require(!cost.is_empty())?;
        let mut stock=BTreeMap::new();
        for item in items.iter().filter(|i|i.flag_id==0) {
            if !usable(item,r) {continue;}
            *stock.entry(item.type_id).or_default()+=item.quantity;
        }
        Ok(Self{cost,stock})
    }
}
pub(super) async fn preflight(ex:&(impl Executor+?Sized),sde:&Sde,r:&Tower,spec:&Spec)->Result<(),CallError>{
    let items=load_items(ex,sde,ItemQuery::Location(r.item_id)).await?;
    require(Bill::load(sde,r,spec,&items,factor(ex,r).await?)?.cycles()>=1)
}

pub(super) fn plan(items:&[Item],cost:&BTreeMap<i32,i64>,cycles:i64,flag:i32)->Result<Vec<(usize,i64)>,CallError>{
    let mut changes=Vec::new();
    for (&id,&n) in cost {
        let mut need=n.checked_mul(cycles).ok_or_else(invalid)?;
        for (idx,item) in items.iter().enumerate().filter(|(_,i)|i.flag_id==flag && i.type_id==id){
            if need==0 {break;}
            let take=item.quantity.min(need);
            changes.push((idx,item.quantity-take));need-=take;
        }
        require(need==0)?;
    }
    Ok(changes)
}

pub(super) async fn inventory(ex: &(impl Executor + ?Sized), sde: &Sde, r: &Tower) -> Result<Vec<Item>, CallError> {
    let items = load_items(ex, sde, ItemQuery::Location(r.item_id)).await?;
    let requests = bays::requests(std::iter::once(r.item_id).chain(items.iter().map(|i| i.item_id)));
    let _locks = infinity_service::items::custody::lock_items(ex, sde, &requests, &[]).await?;
    Ok(items)
}

pub(super) async fn burn(ex:&(impl Executor+?Sized),out:&mut Outbox,items:&[Item],changes:&[(usize,i64)],recipients:&[i64])->Result<(),CallError>{
    let writes=changes.iter().map(|&(idx,qty)|{
        let old=&items[idx];(old.item_id,QuantityChange::new(old,(qty>0).then_some(qty)))
    }).collect();
    require(quantities::apply(ex,&writes).await?)?;
    for &(idx,qty) in changes {
        let old=&items[idx];
        let new=Item{quantity:qty,..old.clone()};
        bays::notify(out,recipients,Some(old),(qty>0).then_some(&new));
    }
    Ok(())
}

pub(super) fn timeline(first:i64,now:i64,period:i64,available:i64)->(i64,i64,bool){
    let periods=1+(now-first)/period;
    let paid=periods.min(available);
    (paid,first+paid*period,paid<periods)
}

pub(super) async fn settle(ex:&(impl Executor+?Sized),out:&mut Outbox,sde:&Sde,r:&mut Tower,settings:&mut Settings,now:i64)->Result<bool,CallError>{
    let Some(first)=r.due_ms.filter(|due|*due<=now) else {return Ok(false)};
    require(r.moon_id.is_some())?;
    match r.phase.as_str() {
        "anchoring"=>transition(r,"anchored",None,None),
        "unanchoring"=>{r.moon_id=None;transition(r,"free",None,None);}
        "online"|"onlining"|"reinforced"=>{
            // The job always points to the earlier clock. None in fuel_due
            // during reinforcement means a missed payment, not free fuel.
            let end=settings.reinforced_until;
            let first=if r.phase=="reinforced" {
                let until=end.ok_or_else(invalid)?;
                if until<=now {settings.reinforced_until=None;}
                match settings.fuel_due {
                    None=>{require(now>=until)?;transition(r,"anchored",None,None);return Ok(true);}
                    Some(next) if next>now=>{
                        require(now>=until)?;
                        settings.fuel_due=None;
                        transition(r,"online",None,Some(next));return Ok(true);
                    }
                    Some(next)=>next,
                }
            }else{first};
            let spec=sde.starbases.deployable(r.type_id).ok_or_else(invalid)?;
            let mut items=inventory(ex,sde,r).await?;
            items.retain(|item|usable(item,r));
            let mut bill=Bill::load(sde,r,spec,&items,factor(ex,r).await?)?;
            let (paid,next,offline)=timeline(first,now,spec.period_ms,bill.cycles());
            let changes=plan(&items,&bill.cost,paid,0)?;
            let recipients=audience(ex,r.corp_id).await?;
            burn(ex,out,&items,&changes,&recipients).await?;
            for (idx,qty) in changes {
                let old=&items[idx];
                *bill.stock.get_mut(&old.type_id).ok_or_else(invalid)?-=old.quantity-qty;
            }
            if let Some(until)=settings.reinforced_until {
                settings.fuel_due=(!offline).then_some(next);
                let start=r.started_ms;
                transition(r,"reinforced",start,Some(until.min(settings.fuel_due.unwrap_or(until))));
            }else{
                settings.fuel_due=None;
                if offline {transition(r,"anchored",None,None);} else {transition(r,"online",None,Some(next));}
            }
            alert(ex,out,r,settings,&bill,&recipients,offline,if offline {next} else {next-spec.period_ms}).await?;
        }
        _=>return Err(invalid()),
    }
    Ok(true)
}

pub(super) async fn after_move(ex:&(impl Executor+?Sized),out:&mut Outbox,sde:&Sde,r:&Tower,settings:&mut Settings,items:&[Item],recipients:&[i64])->Result<(),CallError>{
    let due=if r.phase=="reinforced" {settings.fuel_due}else{r.due_ms};
    if let Some(next)=due.filter(|_|matches!(r.phase.as_str(),"online"|"reinforced")) {
        let spec=sde.starbases.deployable(r.type_id).ok_or_else(invalid)?;
        let bill=Bill::load(sde,r,spec,items,factor(ex,r).await?)?;
        alert(ex,out,r,settings,&bill,recipients,false,next-spec.period_ms).await?;
    }
    Ok(())
}

async fn alert(ex:&(impl Executor+?Sized),out:&mut Outbox,r:&Tower,settings:&mut Settings,bill:&Bill,recipients:&[i64],offline:bool,deadline:i64)->Result<(),CallError>{
    if !settings.notifications || (!offline && bill.cycles()>=24) {return Ok(());}
    let marker=&mut settings.alerts[usize::from(offline)];
    if *marker==Some(deadline){return Ok(());}
    let wants:Vec<_>=bill.cost.keys().map(|id|json!({"typeID":id,"quantity":bill.stock.get(id).copied().unwrap_or_default()})).collect();
    let data=json!({"solarSystemID":r.system_id,"moonID":r.moon_id,"typeID":r.type_id,"corpID":r.corp_id,"allianceID":r.alliance_id,"wants":wants}).to_string();
    for &pilot in recipients {infinity_service::notifications::post(ex,out,pilot,76,7,r.corp_id,&data).await?;}
    *marker=Some(deadline);Ok(())
}
