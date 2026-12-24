//! Upwell custody and timers for ui/services/structure/structureDeployment.py.
//! game.structures references a single game.items root; no services or core installation.
use super::*;
use management::{Change, update};

#[derive(Clone)]
pub(super) struct Anchor {
    pub id:i64, pub dx:f64, pub dz:f64, pub yaw:f64, pub profile:Option<i64>,
    pub name:String, pub description:String, pub weekday:i64, pub hour:i64,
}

pub(super) fn canonical_name(system:&str, name:&str)->Result<String,CallError>{
    require(!name.chars().any(char::is_control))?;
    let prefix=format!("{system} - ");
    let suffix=name.trim().strip_prefix(&prefix).ok_or_else(invalid)?.trim();
    require((3..=32).contains(&suffix.chars().count()) && !suffix.contains(" - "))?;
    Ok(format!("{prefix}{suffix}"))
}

fn description_text(value:&str)->Result<(),CallError>{
    require(value.chars().count()<=1000 && !value.chars().any(char::is_control))
}

fn empty_config(v:&Value)->bool{
    match v {
        Value::Dict(entries)=>entries.is_empty(),
        Value::Instance(_,state)=>matches!(state.as_ref(),Value::Dict(entries) if entries.is_empty()),
        Value::NewObj{data,list,dict}|Value::Reduce{data,list,dict}=>list.is_empty() && dict.is_empty()
            && matches!(data.as_ref(),Value::Tuple(fields) if fields.iter().skip(2).all(|v|matches!(v,Value::None) || matches!(v,Value::Dict(entries) if entries.is_empty()))),
        _=>false,
    }
}

pub(super) fn parse(args:&[Value], system:&str)->Result<Anchor,CallError>{
    let [Value::Int(id),dx,dz,yaw,profile,name,bio,Value::Int(weekday),Value::Int(hour),extra]=args else {return Err(invalid())};
    let dx=dx.as_float().ok_or_else(invalid)?;
    let dz=dz.as_float().ok_or_else(invalid)?;
    let yaw=yaw.as_float().ok_or_else(invalid)?;
    require(*id>0 && dx.hypot(dz)<=800_000.0 && yaw.is_finite() && empty_config(extra))?;
    require((*weekday==255 || (0..=6).contains(weekday)) && (0..24).contains(hour))?;
    let profile=match profile {Value::None=>None,Value::Int(id) if *id>0=>Some(*id),_=>return Err(invalid())};
    let description=bio.as_text().ok_or_else(invalid)?.into_owned();
    description_text(&description)?;
    let name=canonical_name(system,&name.as_text().ok_or_else(invalid)?)?;
    Ok(Anchor{id:*id,dx,dz,yaw,profile,name,description,weekday:*weekday,hour:*hour})
}

pub(crate) async fn handle(c:&mut Client,call:&Call<'_>)->CallResult{
    require(!call.bound)?;
    match (call.method,call.args) {
        ("Anchor",args)=>{
            let system=c.session.int("solarsystemid").ok_or_else(invalid)?;
            let name=c.sde.map.system(system).and_then(|s|s.name.as_deref()).ok_or_else(invalid)?;
            cargo::anchor(c,parse(args,name)?).await?;
        }
        ("RenameStructure",[Value::Int(id),name])=>update(c,*id,Change::Rename(name.as_text().ok_or_else(invalid)?.into_owned())).await?,
        ("Unanchor",[Value::Int(id)])=>update(c,*id,Change::Start).await?,
        ("CancelUnanchor",[Value::Int(id)])=>update(c,*id,Change::Cancel).await?,
        _=>return Err(invalid()),
    }
    Ok(Value::None)
}

pub(crate) async fn set_description(c:&Client,id:i64,value:&str)->Result<(),CallError>{
    description_text(value)?;
    update(c,id,Change::Description(value.into())).await
}

pub(crate) async fn transfer(c:&mut Client,call:&Call<'_>)->CallResult{
    let [Value::Int(id),Value::Int(old),Value::Int(new)]=call.args else {return Err(invalid())};
    require(call.bound && old!=new && *old==Identity::from_session(&c.session).corp_id)?;
    update(c,*id,Change::Transfer(*new)).await?;
    Ok(Value::None)
}
