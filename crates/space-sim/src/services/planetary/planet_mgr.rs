//! planetMgr calls from clientPlanet.py, planetSvc.py and journal.py.
//! game.pi_* and authenticated session data back all responses. Administrative
//! shortcuts and synthetic resource layers are intentionally unavailable.
use super::*;
use crate::services::combat::loaded::{LoadedHolds,Settlement};
use infinity_core::time::filetime_now;
use infinity_service::values::{rowset,value_field};
use wire::positive;

pub(super) async fn dispatch(c:&mut Client,call:&Call<'_>)->Option<CallResult>{
    match call.method{
        "GetPlanetsForChar"|"GetMyLaunchesDetails"|"DeleteLaunch"|"GetPlanetInfo"|"GetFullNetworkForOwner"|
        "GetCommandPinsForPlanet"|"GetExtractorsForPlanet"|"GetPlanetResourceInfo"|"GetResourceData"|
        "GetProgramResultInfo"|"UserUpdateNetwork"|"UserAbandonPlanet"|"UserTransferCommodities"|"UserLaunchCommodities"|
        "GMGetLocalDistributionReport"|"GMGetCompleteResource"|"GMGetSynchedServerState"|"GMForceInstallProgram"|
        "GMConvertCommandCenter"|"GMAddCommodity"|"GMRunDepletionSim"|"GMCreateNuggetLayer"=>Some(handle(c,call).await),
        _=>None,
    }
}
async fn handle(c:&mut Client,call:&Call<'_>)->CallResult{
    let me=Identity::from_session(&c.session);
    let owner=me.char_id;
    let now=filetime_now();
    if call.method.starts_with("GM"){
        let authorized=c.login.role&ROLE_GML!=0&&owner>0;
        tracing::info!(user=c.login.user_id,owner,method=call.method,authorized,"planetary diagnostic request");
        if !authorized||!matches!(call.method,"GMGetLocalDistributionReport"|"GMGetCompleteResource"|"GMGetSynchedServerState"){return Err(denied())}
    }
    if owner<=0{return Err(denied())}
    let db=&c.db;
    let sde=&*c.sde;
    match (call.method,call.args){
        ("GetPlanetsForChar",[])=>{
            let rows=network::colonies(db,owner).await?;
            return Ok(Value::List(rows.into_iter().map(|(id,count)|Ok(wire::summary(wire::planet(sde,id)?,count))).collect::<Result<Vec<_>,CallError>>()?))
        }
        ("GetMyLaunchesDetails",[])=>{
            let rows=launch::history(db,owner).await?;
            return Ok(rowset(&["launchID","itemID","solarSystemID","planetID","launchTime","x","y","z"],rows.into_iter().map(|r|vec![Value::Int(r.launch_id),Value::Int(r.item_id),Value::Int(r.solar_system_id),Value::Int(r.planet_id),Value::Int(r.launch_time),Value::Float(r.x),Value::Float(r.y),Value::Float(r.z)]).collect()))
        }
        ("DeleteLaunch",[id])=>{
            if !launch::forget(db,owner,positive(id)?,now).await?{return Err(denied())}
            c.notify("OnPILaunchesChange",vec![]);
            return Ok(Value::None)
        }
        _=>{}
    }
    if !call.bound{return Err(invalid())}
    let planet=wire::planet(sde,positive(call.bind_params.ok_or_else(invalid)?)?)?;
    let id=planet.id;
    match (call.method,call.args){
        ("GetFullNetworkForOwner",[v,who]) if positive(v)?==id=>{
            let who=positive(who)?;
            let pins=network::public(db,id,Some(who),now).await?;
            let links=network::links(db,who,id).await?;
            Ok(Value::tuple([Value::list(pins.iter().map(|p|wire::public(p,p.type_id))),Value::list(links.into_keys().map(|(a,b)|Value::tuple([Value::Int(a),Value::Int(b)])))]))
        }
        ("GetCommandPinsForPlanet",[v]) if positive(v)?==id=>{
            let pins=network::public(db,id,None,now).await?;
            Ok(Value::Dict(pins.iter().filter(|p|p.is_cc).map(|p|(Value::Int(p.owner),wire::public(p,p.type_id))).collect()))
        }
        ("GetExtractorsForPlanet",[v]) if positive(v)?==id=>{
            let pins=network::public(db,id,None,now).await?;
            Ok(Value::list(pins.iter().filter_map(|p|Some(wire::public(p,*sde.planetary.resources.get(&planet.ty)?.get(&p.extracting?)?)))))
        }
        ("GetPlanetResourceInfo",[])=>survey::report(db,sde,planet,now,None).await,
        ("GetResourceData",[info])=>survey::scan(db,sde,me,planet,wire::ty(value_field(info,"resourceTypeID").ok_or_else(invalid)?)?,now,None).await,
        ("GMGetCompleteResource",[v,layer])=>survey::scan(db,sde,me,planet,wire::ty(v)?,now,Some(&layer.as_text().ok_or_else(invalid)?)).await,
        ("GMGetLocalDistributionReport",[v,coords]) if positive(v)?==id=>{
            let [lon,lat]=wire::seq(coords)? else{return Err(invalid())};
            survey::report(db,sde,planet,now,Some(wire::point(lat,lon)?)).await
        }
        ("GMGetSynchedServerState",[v]) if positive(v)?!=owner=>Err(denied()),
        ("GetPlanetInfo"|"UserAbandonPlanet",[])|("GMGetSynchedServerState"|"UserUpdateNetwork",[_])|
        ("UserLaunchCommodities"|"UserTransferCommodities",[_,_])|("GetProgramResultInfo",[_,_,_,_])=>{
            transact(c,me,planet,call,now).await
        }
        _=>Err(invalid()),
    }
}

async fn transact(c:&mut Client,me:Identity,planet:Planet,call:&Call<'_>,now:i64)->CallResult{
    let (deploy,charge)=match (call.method,call.args){
        ("UserUpdateNetwork",[stream])=>commands::locks(&c.sde,stream)?,
        _=>(false,call.method=="UserLaunchCommodities"),
    };
    let world=c.world.clone();
    let db=c.db.clone();
    let sde=c.sde.clone();
    let _market=if charge{Some(infinity_economy::market::lock().await)}else{None};
    let mut ship_guard=None;
    let mut holds=None;
    if deploy{
        let bad=||refuse(MSG_CANNOT_BUILD_COMMAND_PIN_WITHOUT_SHIP);
        let ship=me.ship_id.filter(|_|me.station_id.is_none()&&me.system_id==Some(planet.system)).ok_or_else(bad)?;
        if world.with(planet.system,move|s|s.pilot_ball(me.char_id).map(|b|b.id)).await.flatten()!=Some(ship){return Err(bad())}
        ship_guard=Some(world.lock_ship(ship).await);
        let armed=LoadedHolds::arm(&world,&[(planet.system,ship)],bad()).await?;
        let mut locked=LoadedHolds::lock(&world,armed,bad()).await?;
        if world.with(planet.system,move |s|s.pilot_ball(me.char_id).map(|b|b.id)).await.flatten()!=Some(ship){
            return locked.finish(&db,&world,Err(bad()),&[]).await
        }
        locked.may_execute(); holds=Some(locked);
    }
    let settlement=holds.as_ref().map(LoadedHolds::settlement);
    let method=call.method.to_owned();
    let args=std::sync::Arc::new(call.args.to_vec());
    let result=db.transaction(move|tx,out:&mut Outbox|{
        let (sde,method,args,settlement)=(sde.clone(),method.clone(),args.clone(),settlement.clone());
        Box::pin(async move {execute(tx,out,&sde,me,planet,now,&method,&args,settlement.as_ref()).await})
    },move |(value,row):(Value,Option<launch::Launch>),out:Outbox|async move{
        if let Some(row)=row{
            if let Err(error)=crate::space::planetary_launch::publish(&c.world,&row).await{
                tracing::warn!(?error,launch=row.launch_id,"committed launch publication failed");
            }
        }
        crate::db::outbox::dispatch_client(value,out,c)
    }).await;
    let result=if let Some(holds)=holds{holds.finish(&db,&world,result,&[]).await}else{result};
    drop(ship_guard);
    result
}
async fn execute(tx:&impl Executor,out:&mut Outbox,sde:&Sde,me:Identity,planet:Planet,now:i64,method:&str,args:&[Value],settlement:Option<&Settlement>)->ResultOf<(Value,Option<launch::Launch>)>{
    let mut state=surface::load_and_advance(tx,sde,me.char_id,planet.id,now).await?;
    let n=&mut state.current;
    let mut launched=None;
    let result=match (method,args){
        ("GetPlanetInfo",[])=>wire::info(Some(planet),(n.revision>0).then_some(&*n),sde)?,
        ("GetProgramResultInfo",_)=>return Ok((survey::preview(tx,sde,me,planet,n,args).await?,None)),
        ("GMGetSynchedServerState",[_])=>{
            if n.revision==0{return Err(refuse(MSG_CANNOT_MANAGE_PLANET_WITHOUT_COMMAND_CENTER))}
            Value::tuple([Value::Int(filetime_now().saturating_sub(now)),wire::info(None,Some(n),sde)?])
        }
        ("UserAbandonPlanet",[])=>{
            if n.revision==0||!save::abandon(tx,n).await?{return Err(refuse(MSG_CANNOT_MODIFY_ABANDONED_COLONY))}
            return Ok((Value::None,None))
        }
        ("UserUpdateNetwork",[stream])=>{
            if let Some(settle)=settlement{
                use infinity_storage::dao::items::parent_locks::{self,LockRequest,LockStrength};
                let ship=me.ship_id.ok_or_else(denied)?;
                let mut requests=settle.item_requests();
                requests.push(LockRequest{item_id:ship,strength:LockStrength::Update});
                requests.push(LockRequest{item_id:commands::deployment_item(sde,stream)?,strength:LockStrength::Update});
                let _items=parent_locks::lock(tx,&[ship],&requests).await?;
                settle.settle_in(tx,out).await?;
                settle.refresh_cargo_on_commit(out);
            }
            commands::apply(tx,out,sde,me,planet,n,stream).await?;
            wire::info(None,Some(n),sde)?
        }
        ("UserTransferCommodities",[path,goods])=>{
            if n.revision==0{return Err(refuse(MSG_CANNOT_MANAGE_PLANET_WITHOUT_COMMAND_CENTER))}
            let ids=wire::seq(path)?.iter().map(positive).collect::<Result<Vec<_>,_>>()?;
            inventory::transfer(sde,&mut state,&ids,&wire::goods(goods)?)?
        }
        ("UserLaunchCommodities",[id,goods])=>{
            launched=Some(economy::launch(tx,out,sde,n,positive(id)?,&wire::goods(goods)?).await?);
            Value::Int(n.time)
        }
        _=>return Err(invalid()),
    };
    state.persist_delta(tx).await?;
    Ok((result,launched))
}
