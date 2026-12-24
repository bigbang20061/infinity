//! orbitalConfiguration.py and importExportUI.py via the shared broker codec.
//! POCO preferences live in game.customs_settings. No ACL or cached quotation.
use super::*;
use crate::services::skyhooks::{authority,planet_orbital_registry_broker as codec};
use infinity_storage::dao::skyhooks::SettingsRow;

pub(super) fn decode(args:&[Value])->Result<Settings,CallError>{
    let s=codec::decode(args)?;
    require(s.take_acl.is_none() && (0..24).contains(&s.reinforce_hour)
        && (-10.0..=10.0).contains(&s.standing)
        && s.tax_rates.iter().flatten().all(|rate|(0.0..=1.0).contains(rate)))?;
    Ok(Settings{hour:s.reinforce_hour as i32,rates:s.tax_rates,standing:s.standing,
        allow_alliance:s.allow_alliance,allow_standings:s.allow_standings})
}

pub(crate) async fn registry(c:&Client,call:&Call<'_>)->Option<CallResult>{
    match bound(c,call).await {
        Ok(Some((who,o)))=>Some(run(c,call,who,o).await),
        Ok(None)=>None,Err(e)=>Some(Err(e)),
    }
}
async fn run(c:&Client,call:&Call<'_>,who:Identity,o:Office)->CallResult{
    let id=o.item_id;
    let update=match (call.method,call.args) {
        ("GetTaxRate",[_])=>{
            let quote=exchange::tax_rate(&c.db,&c.sde,&o.into(),who.char_id).await?;
            return Ok(quote.map_or(Value::None,Value::Float))
        }
        ("GetSettingsInfo",[_])=>None,
        ("UpdateSettings",args)=>Some(decode(args)?),
        _=>return Err(invalid()),
    };
    require(o.type_id==POCO && o.owner_id==who.corp_id)?;
    c.db.transaction(|tx,_:&mut Outbox|Box::pin(async move {
        pilot(tx,who).await?;
        authority::manage(tx,who.char_id,o.owner_id).await?;
        let locked=store::lock(tx,id).await?.ok_or_else(invalid)?;
        require(locked.owner_id==o.owner_id && locked.system_id==o.system_id && locked.type_id==POCO)?;
        if let Some(s)=update {
            require(store::configure(tx,id,&s).await?)?;
            return Ok(Value::None)
        }
        let s=store::settings(tx,id).await?;
        Ok(codec::encode(&SettingsRow{item_id:id,reinforce_hour:i64::from(s.hour),tax_rates:s.rates,
            standing:s.standing,allow_alliance:s.allow_alliance,allow_standings:s.allow_standings,take_acl:None}))
    }),|value,out|async move {dispatch_world(value,out,&c.world)}).await
}
