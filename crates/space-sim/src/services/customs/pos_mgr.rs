//! menusvc.py and orbitalMaterialUI.py: only gantries accept orbital commands.
//! The game.customs_offices lock serializes inventory, loss and scheduling.
//! A finished office cannot be unanchored.
use super::*;

pub(crate) async fn orbital(c:&Client,call:&Call<'_>)->Option<CallResult>{
    match bound(c,call).await {
        Ok(Some((who,o)))=>Some(run(c,call,who,o).await),
        Ok(None)=>None,Err(e)=>Some(Err(e)),
    }
}
async fn run(c:&Client,call:&Call<'_>,who:Identity,o:Office)->CallResult{
    require(call.args.len()==1 && o.type_id==GANTRY && o.owner_id==who.corp_id)?;
    // typeDogma[3962] attributes 556, 676 and 677, expressed in seconds.
    let (next,delay)=match (call.method,o.state){
        ("AnchorOrbital",FREE)=>(ANCHORING,5),
        ("UnanchorOrbital",ANCHORED)=>(UNANCHORING,900),
        ("OnlineOrbital",ANCHORED)=>(UPGRADING,900),
        _=>return Err(invalid()),
    };
    deployment::present(c,who,o,next==UPGRADING).await?;
    let row=c.db.transaction(|tx,out:&mut Outbox|{
        let sde=c.sde.clone();
        Box::pin(async move {
            authorize(tx,&sde,who).await?;
            require(store::lock(tx,o.item_id).await?==Some(o))?;
            if next==UPGRADING {bays::consume(tx,out,&sde,&o).await?;}
            else {deployment::empty(tx,o.item_id).await?;}
            let now=filetime_now();
            jobs::begin(tx,&o,next,now,now+delay*FILETIME_SECOND).await
        })
    },|row,out|async move {dispatch_world(row,out,&c.world)}).await?;
    scheduler::wake();
    c.world.project_customs(row,false).await.map_err(db_err)?;
    Ok(Value::None)
}
