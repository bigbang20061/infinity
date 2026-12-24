//! importExportUI.py and spaceportPin.py: live quotes and all-or-nothing
//! exchange between game.items and committed game.pi_pin_contents.
use super::{bays::{self, bad, Bay},orbital::{Endpoint,Kind}};
use crate::{client::Client, db::outbox::{Outbox,dispatch_client}, services::planetary::surface};
use infinity_core::{consts::containers::OWNER_TOKEN, isk::IskAmount,time::filetime_now};
use infinity_economy::wallets::{journal,ownership::FinancialOwner};
use infinity_sde::Sde;
use infinity_service::{call::{Call,CallError,CallResult,user_error},identity::Identity,skills};
use infinity_storage::{Executor,dao::{alliances,corporations::registry,customs,orgs,skyhooks,planetary::Goods,wallets::journal::Entry}};
use marshal::Value;
use std::{collections::BTreeMap,sync::Arc};

/// Customs Code Expertise, dogma 1925. InterBus's dogma 1780 is exempt.
const EXPERTISE:i32=33467;
const INTERBUS_RATE:f64=0.17;
/// Server policy: empire levy in systems displayed as 0.5 or higher.
const EMPIRE_THRESHOLD:f64=0.45;
const EMPIRE_PERCENT:i32=10;
const MAX_LEVEL:i32=5;
/// appConst.py planetary journal types.
const IMPORT:i32=96;
const EXPORT:i32=97;
/// Server quote tolerance, not a rounding rule for money.
const TOLERANCE:f64=1e-9;

#[derive(Clone,Copy)]
struct Rates { npc:f64, corp:f64 }
impl Rates {
    fn total(self)->f64 {self.npc+self.corp}
}

fn band(standing:f64)->usize {
    // Same ordered tax slots as orbitalConfiguration.py / skyhook settings.
    const HORRIBLE:f64=-5.;
    const BAD:f64=-0.01;
    const GOOD:f64=0.01;
    const HIGH:f64=5.;
    if standing<=HORRIBLE {2} else if standing<BAD {3} else if standing>=HIGH {6}
    else if standing>=GOOD {5} else {4}
}
async fn player_tax(tx:&impl Executor,o:&Endpoint,id:i64)->Result<Option<f64>,CallError>{
    let settings=match o.kind {
        Kind::Office{..}=>customs::settings(tx,o.item_id).await?,
        Kind::Skyhook=>{
            let s=skyhooks::settings::read(tx,o.item_id).await?.ok_or_else(bad)?;
            customs::Settings{hour:i32::try_from(s.reinforce_hour).map_err(|_|bad())?,rates:s.tax_rates,standing:s.standing,
                allow_alliance:s.allow_alliance,allow_standings:s.allow_standings}
        }
    };
    let corp=registry::character_corp(tx,id).await?.ok_or_else(bad)?;
    if corp==o.owner_id {return Ok(settings.rates[0])}
    let alliance=alliances::live_corporation_alliance(tx,corp).await?.flatten();
    if settings.allow_alliance && alliance.is_some() && alliance==alliances::live_corporation_alliance(tx,o.owner_id).await?.flatten(){
        return Ok(settings.rates[1])
    }
    if !settings.allow_standings {return Ok(None)}
    let contacts=orgs::contacts(tx,o.owner_id).await?;
    let standing=[Some(id),Some(corp),alliance].into_iter().flatten()
        .find_map(|key|contacts.iter().find(|c|c.id==key).map(|c|c.relationship)).unwrap_or_default();
    Ok(if standing>=settings.standing {settings.rates[band(standing)]} else {None})
}
fn empire_rate(level:i32)->f64 {
    f64::from(EMPIRE_PERCENT-level.clamp(0,MAX_LEVEL))/100.
}
async fn rates(tx:&impl Executor,sde:&Sde,o:&Endpoint,id:i64)->Result<Option<Rates>,CallError>{
    if id<=0 {return Ok(None)}
    if let Kind::Office{state,..}=o.kind {
        if state!=customs::ANCHORED {return Ok(None)}
        if o.type_id==customs::INTERBUS {return Ok(Some(Rates{npc:INTERBUS_RATE,corp:0.}))}
        if o.type_id!=customs::POCO {return Ok(None)}
    }
    let Some(corp)=player_tax(tx,o,id).await? else{return Ok(None)};
    if !(0.0..=1.0).contains(&corp){return Err(bad())}
    if o.kind==Kind::Skyhook {return Ok(Some(Rates{npc:0.,corp}))}
    let security=sde.map.system(o.system_id).and_then(|v|v.security).ok_or_else(bad)?;
    let npc=if security>=EMPIRE_THRESHOLD {
        let level=skills::snapshot_at(tx,sde,id,filetime_now()).await?.level(EXPERTISE);
        empire_rate(level)
    } else {0.};
    Ok(Some(Rates{npc,corp}))
}
pub(super) async fn tax_rate(tx:&impl Executor,sde:&Sde,o:&Endpoint,id:i64)->Result<Option<f64>,CallError>{
    Ok(rates(tx,sde,o,id).await?.map(Rates::total))
}
pub(crate) async fn skyhook_quote(resources:&crate::services::skyhooks::model::Resources,me:Identity,item:i64)->Result<Option<f64>,CallError>{
    let o=Endpoint::skyhook(skyhooks::read(&resources.db,item).await?.ok_or_else(bad)?)?;
    o.visible(&resources.world,me).await?;
    tax_rate(&resources.db,&resources.sde,&o,me.char_id).await
}
pub(super) fn denied(o:&Endpoint)->CallError {
    user_error("PortStandingCheckFail",vec![("corpName".into(),Value::tuple([Value::Int(OWNER_TOKEN),Value::Int(o.owner_id)]))])
}

struct Request {pin:i64,imports:BTreeMap<i64,i64>,exports:Goods,quote:f64}
fn positive(value:&Value)->Result<i64,CallError>{
    match value {Value::Int(n) if *n>0=>Ok(*n),_=>Err(bad())}
}
fn parse(args:&[Value])->Result<Request,CallError>{
    let [pin,Value::Dict(input),Value::Dict(output),quote]=args else{return Err(bad())};
    let quote=match quote {Value::Float(v) if v.is_finite()=>*v,Value::Int(v)=>*v as f64,_=>return Err(bad())};
    if input.is_empty() && output.is_empty(){return Err(user_error("PleaseSelectCommoditiesToImport",vec![]))}
    let mut imports=BTreeMap::new();
    let mut exports=Goods::new();
    for (k,q) in input {
        if imports.insert(positive(k)?,positive(q)?).is_some(){return Err(bad())}
    }
    for (k,q) in output {
        let ty=i32::try_from(positive(k)?).map_err(|_|bad())?;
        if exports.insert(ty,positive(q)?).is_some(){return Err(bad())}
    }
    Ok(Request{pin:positive(pin)?,imports,exports,quote})
}

// Use the shortest round-tripping decimal for the configured fraction. Avoid
// floating multiplication at half-cent boundaries, including fractional imports.
fn charge(base:IskAmount,rate:f64)->Result<IskAmount,CallError>{
    if rate==0. || base.is_zero(){return IskAmount::from_cents(0).ok_or_else(bad)}
    let text=rate.to_string();
    let (whole,part)=text.split_once('.').unwrap_or((&text,""));
    let Some(denominator)=10_u128.checked_pow(part.len() as u32) else {
        // Such tiny rates cannot reach half a cent even at maximum cargo.
        return IskAmount::from_cents(0).ok_or_else(bad)
    };
    let numerator=whole.bytes().chain(part.bytes()).fold(0_u128,|n,c|n*10+u128::from(c-b'0'));
    base.checked_mul_ratio(numerator,denominator).ok_or_else(bad)
}
fn basis(sde:&Sde,goods:&Goods,factor:f64)->Result<IskAmount,CallError>{
    let mut total=0_i128;
    for (&ty,&q) in goods {
        let unit=IskAmount::from_isk(sde.planetary.commodities.get(&ty).ok_or_else(bad)?.export_tax*factor)?;
        total=total.checked_add(unit.cents().checked_mul(i128::from(q)).ok_or_else(bad)?).ok_or_else(bad)?;
    }
    IskAmount::from_cents(total).ok_or_else(bad)
}
async fn execute(tx:&impl Executor,out:&mut Outbox,sde:&Sde,me:Identity,expected:Endpoint,r:&Request)->CallResult{
    let now=filetime_now();
    let mut surface=surface::load_and_advance(tx,sde,me.char_id,expected.planet_id,now).await?;
    let o=expected.locked(tx,me).await?;
    let rates=rates(tx,sde,&o,me.char_id).await?.ok_or_else(||denied(&o))?;
    if (rates.total()-r.quote).abs()>TOLERANCE {return Err(user_error("TaxChanged",vec![]))}
    let (incoming,outgoing)=surface.tax_factors(r.pin)?;
    let mut bay=Bay::load(tx,sde,&o,me.char_id).await?;
    let mut imports=Goods::new();
    for (&id,&qty) in &r.imports {
        let ty=bay.take(id,qty)?;
        bays::add(&mut imports,ty,qty)?;
    }
    surface.apply_spaceport_delta(r.pin,&imports,&r.exports)?;
    bay.check(sde,&r.exports)?;
    for (entry_type_id,base) in [(IMPORT,basis(sde,&imports,incoming)?),(EXPORT,basis(sde,&r.exports,outgoing)?)] {
        for (player,rate) in [(false,rates.npc),(true,rates.corp)] {
            let amount=charge(base,rate)?;
            if amount.is_zero(){continue}
            let entry=Entry{actor_id:me.char_id,entry_type_id,owner_id1:me.char_id,
                owner_id2:if player{o.owner_id}else{o.planet_id},reference_id:o.planet_id,
                created_at:now,description:"",market_transaction_id:None,order_id:None,side:0};
            let payer=FinancialOwner::cash(me.char_id);
            if player {
                journal::transfer(tx,out,payer,FinancialOwner::cash(o.owner_id),amount,&entry).await?;
            }else{journal::debit(tx,out,payer,amount,&entry).await?;}
        }
    }
    surface.persist_delta(tx).await?;
    bay.commit(tx,out,sde,&r.exports).await?;
    out.notify_pilot(me.char_id, "OnMajorPlanetStateUpdate", vec![Value::Int(o.planet_id)]);
    Ok(Value::None)
}
pub(crate) async fn run(c:&mut Client,call:&Call<'_>,destination:i64)->CallResult{
    if !call.bound || !matches!(call.kwargs,Value::None) && !matches!(call.kwargs,Value::Dict(v) if v.is_empty()){
        return Err(bad())
    }
    let request=Arc::new(parse(call.args)?);
    let me=Identity::from_session(&c.session);
    let o=Endpoint::find(c,destination).await?.ok_or_else(bad)?;
    if me.system_id!=Some(o.system_id)||me.char_id<=0||o.type_id==customs::GANTRY{return Err(bad())}
    let db=c.db.clone();
    let sde=c.sde.clone();
    let _market=infinity_economy::market::lock().await;
    o.visible(&c.world,me).await?;
    db.transaction(move|tx,out:&mut Outbox|{
        let (sde,r)=(sde.clone(),request.clone());
        Box::pin(async move {execute(tx,out,&sde,me,o,&r).await})
    },move|value,out:Outbox|async move{dispatch_client(value,out,c)}).await
}

#[cfg(test)]
mod tests;
