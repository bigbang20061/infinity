//! Lazy event simulation of eve/common/script/planet/baseColony.py and processPin.py.
//! Only the loaded graph and resident schematics are read. No timer, SQL or offline cap.
use super::*;
use inventory::{recipe,receive,debit,credit};

pub(super) fn cycle(sde:&Sde,p:&Pin)->ResultOf<i64>{
    let ticks=if let Some(g)=p.program {g.cycle_time} else {
        let seconds=recipe(sde,p)?.cycle_seconds;
        if seconds>i64::MAX/FILETIME_SECOND{return Err(invalid())}
        infinity_core::time::filetime_ticks_from_seconds(seconds)
    };
    if ticks<=0{return Err(invalid())}
    Ok(ticks)
}
fn enough(p:&Pin,r:&pi::Schematic)->bool{
    r.inputs.iter().all(|(t,q)|p.contents.get(t).is_some_and(|have|have>=q))
}
fn due(sde:&Sde,p:&Pin,now:i64)->ResultOf<Option<i64>>{
    if !p.active {
        if p.schematic_id.is_none(){return Ok(None)}
        if enough(p,recipe(sde,p)?){return Ok(Some(now))}
        if !(p.has_received_inputs||p.received_inputs_last_cycle){return Ok(None)}
    }
    let step=cycle(sde,p)?;
    Ok(Some(match p.last_run_time{None=>now,Some(t)=>t.checked_add(step).ok_or_else(invalid)?.max(now)}))
}
fn run(sde:&Sde,p:&mut Pin,now:i64)->ResultOf<Goods>{
    p.last_run_time=Some(now);
    if let Some(g)=p.program{
        let q=ecu::yield_at(sde,p.type_id,g,now)?;
        p.active=now<g.expiry_time;
        return Ok(if q>0{Goods::from([(g.resource_type_id,q)])}else{Goods::new()})
    }
    let r=recipe(sde,p)?;
    let output=if p.active{r.outputs.clone()}else{Goods::new()};
    p.active=enough(p,r);
    if p.active{for (&t,&q) in &r.inputs{debit(&mut p.contents,t,q)?;}}
    p.received_inputs_last_cycle=std::mem::take(&mut p.has_received_inputs);
    Ok(output)
}
fn pull(sde:&Sde,n:&mut Network,dst:i64)->ResultOf<()>{
    for r in n.routes.values().filter(|r|r.path.last()==Some(&dst)){
        let src=*r.path.first().ok_or_else(invalid)?;
        let a=pin(n,src)?;
        if !storage(sde,a){continue}
        let t=r.commodity_type_id;
        if let Some(&stock)=a.contents.get(&t){
            let moved=receive(sde,n.pins.get_mut(&dst).ok_or_else(invalid)?,t,stock.min(r.quantity))?;
            if moved>0{debit(&mut n.pins.get_mut(&src).ok_or_else(invalid)?.contents,t,moved)?;}
        }
    }
    Ok(())
}
fn output(sde:&Sde,n:&mut Network,src:i64,mut goods:Goods,wake:&mut BTreeSet<i64>)->ResultOf<()>{
    let from_storage=storage(sde,pin(n,src)?);
    let mut priorities=Vec::new();
    // colonyData.py combines parallel routes before sorting the destinations.
    let mut combined=BTreeMap::<(i64,i32),i64>::new();
    for r in n.routes.values().filter(|r|r.path.first()==Some(&src)&&goods.contains_key(&r.commodity_type_id)){
        let dst=*r.path.last().ok_or_else(invalid)?;
        let quantity=combined.entry((dst,r.commodity_type_id)).or_default();
        *quantity=quantity.checked_add(r.quantity).ok_or_else(invalid)?;
    }
    for ((dst,t),quantity) in combined{
        let p=pin(n,dst)?;
        let store=storage(sde,p);
        let score=if store {inventory::free(sde,p)? as f64} else {
            let inputs=&recipe(sde,p)?.inputs;
            1.0-inputs.iter().map(|(t,q)|p.contents.get(t).copied().unwrap_or_default() as f64 / *q as f64).sum::<f64>()/inputs.len() as f64
        };
        priorities.push((store,score,(dst,t,quantity)));
    }
    priorities.sort_unstable_by(|a,b|a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    let mut next=BTreeMap::<i64,Goods>::new();
    let count=priorities.len();
    for (i,(store,_,(dst,t,q))) in priorities.into_iter().enumerate(){
        let Some(&available)=goods.get(&t) else{continue};
        let share=if store {1+(available-1)/(count-i) as i64}else{available};
        let moved=receive(sde,pin_mut(n,dst)?,t,q.min(share))?;
        if moved==0{continue}
        debit(&mut goods,t,moved)?;
        if from_storage{debit(&mut pin_mut(n,src)?.contents,t,moved)?;}
        if store&&!from_storage{credit(next.entry(dst).or_default(),t,moved)?;}else if !store{wake.insert(dst);}
    }
    for (dst,received) in next{output(sde,n,dst,received,wake)?;}
    Ok(())
}
pub(super) fn stimulate(sde:&Sde,n:&mut Network,id:i64)->ResultOf<()>{
    let p=pin(n,id)?;
    if storage(sde,p){output(sde,n,id,p.contents.clone(),&mut BTreeSet::new())?;}
    else if p.schematic_id.is_some(){pin_mut(n,id)?.has_received_inputs=true;}
    Ok(())
}
pub(super) fn advance(sde:&Sde,n:&mut Network,end:i64)->ResultOf<()>{
    if end<=n.time{return Ok(())}
    let mut queue=BTreeSet::new();
    let mut scheduled=BTreeMap::new();
    let mut wake:BTreeSet<_>=n.pins.keys().copied().collect();
    loop{
        while let Some(id)=wake.pop_first(){
            if let Some(old)=scheduled.remove(&id){queue.remove(&(old,id));}
            if let Some(at) = due(sde, pin(n,id)?, n.time)?.filter(|at| *at < end) {
                queue.insert((at,id)); scheduled.insert(id,at);
            }
        }
        let Some((at,id))=queue.pop_first() else{break};
        scheduled.remove(&id);
        n.time=at;
        let goods=run(sde,pin_mut(n,id)?,at)?;
        if pin(n,id)?.schematic_id.is_some(){pull(sde,n,id)?;}
        wake.insert(id);
        if !goods.is_empty(){output(sde,n,id,goods,&mut wake)?;}
    }
    n.time=end;
    Ok(())
}
