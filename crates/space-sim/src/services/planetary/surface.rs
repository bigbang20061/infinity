//! Transaction-local surface authority for baseColony.py. The caller supplies
//! the authenticated owner and transaction. game.pi_* contains no orbital ledger;
//! customs stock, access and taxes stay with the orbital operation.
use super::*;
use infinity_storage::dao::characters;

pub(crate) struct Surface<'a>{
    sde:&'a Sde,
    original:Network,
    pub(super) current:Network,
}
pub(crate) async fn load_and_advance<'a>(tx:&impl Executor,sde:&'a Sde,owner:i64,planet:i64,now:i64)->ResultOf<Surface<'a>>{
    characters::selection::lock_character(tx,owner).await?;
    let original=network::load(tx,owner,planet).await?.unwrap_or_else(||Network{owner,planet,time:now,..Default::default()});
    let mut current=original.clone();
    simulation::advance(sde,&mut current,now)?;
    Ok(Surface{sde,original,current})
}
/// Use the same fixed-point commodity volumes on both sides of the transfer.
pub(crate) fn orbital_volume(sde:&Sde, goods:&Goods)->ResultOf<f64>{
    inventory::volume(sde,goods).map(inventory::meters)
}
impl Surface<'_>{
    pub(crate) fn spaceport_snapshot(&self,id:i64)->ResultOf<(&Goods,i64,i64)>{
        let p=pin(&self.current,id)?;
        if kind(self.sde,p)?!=pi::GROUP_SPACEPORT{return Err(denied())}
        Ok((&p.contents,inventory::capacity(self.sde,p)?,inventory::volume(self.sde,&p.contents)?))
    }
    /// spaceportPin.py applies these pin attributes to commodity attribute 1640.
    pub(crate) fn tax_factors(&self,id:i64)->ResultOf<(f64,f64)>{
        const IMPORT_COST:i32=1638;
        const EXPORT_COST:i32=1639;
        let p=pin(&self.current,id)?;
        if kind(self.sde,p)?!=pi::GROUP_SPACEPORT{return Err(denied())}
        Ok((attr(self.sde,p.type_id,IMPORT_COST)?,attr(self.sde,p.type_id,EXPORT_COST)?))
    }
    pub(crate) fn apply_spaceport_delta(&mut self,id:i64,imports:&Goods,exports:&Goods)->ResultOf<()>{
        let (stock,limit,_)=self.spaceport_snapshot(id)?;
        let mut next=stock.clone();
        for (&t,&q) in exports{inventory::debit(&mut next,t,q)?;}
        for (&t,&q) in imports{inventory::credit(&mut next,t,q)?;}
        if inventory::volume(self.sde,&next)?>limit{return Err(notify_error(INSUFFICIENT_CAPACITY))}
        pin_mut(&mut self.current,id)?.contents=next;
        if !imports.is_empty(){simulation::stimulate(self.sde,&mut self.current,id)?;}
        Ok(())
    }
    pub(crate) async fn persist_delta(self,tx:&impl Executor)->ResultOf<()>{
        if self.current!=self.original&&!save::delta(tx,&self.original,&self.current).await?{return Err(notify_error(NOT_READY))}
        Ok(())
    }
}
