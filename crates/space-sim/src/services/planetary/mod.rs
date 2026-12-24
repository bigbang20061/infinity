//! planetMgr entry and shared context for eve/client/script/environment/planetSvc.py.
//! Resident SDE and game.pi_* back surface operations. No orbital customs policy.
use crate::{client::Client, db::outbox::Outbox};
use infinity_core::{consts::*,messages::planetary::*};
use infinity_sde::{Sde,planetary as pi};
use infinity_service::{call::{Call,CallResult,CallError,user_error,notify_error},identity::Identity,values::keyval};
use infinity_storage::{Executor,dao::planetary::{Goods,Network,Pin,Point,Program,Route,network,launch,save}};
use marshal::Value;
use std::collections::{BTreeMap,BTreeSet};

#[cfg(all(test, feature = "tests-content", feature = "tests-ships"))]
mod acceptance;
mod commands;
mod economy;
mod ecu;
mod inventory;
mod planet_mgr;
mod resources;
mod simulation;
pub(crate) mod surface;
mod survey;
mod topology;
mod wire;

type ResultOf<T> = Result<T,CallError>;
#[derive(Clone,Copy)]
struct Planet {id:i64,system:i64,ty:i32,radius:f64,index:Option<i64>}
fn invalid()->CallError {notify_error(INVALID_REQUEST)}
fn denied()->CallError {notify_error(ACCESS_DENIED)}
fn refuse(msg:&str)->CallError {user_error(msg,vec![])}
fn typed(ty:i32)->Value {
    /// eve/common/lib/appConst.py UE_TYPEID.
    const TYPE:i64=4;
    Value::tuple([Value::Int(TYPE),int(ty)])
}
fn type_error(msg:&str,ty:i32)->CallError {user_error(msg,vec![("typeName".into(),typed(ty))])}
fn int(id:i32)->Value {Value::Int(i64::from(id))}
fn attr(sde:&Sde,ty:i32,key:i32)->ResultOf<f64>{
    sde.types.attribute(ty,key).or_else(||sde.dogma.attribute(key)?.default_value).filter(|v|v.is_finite()).ok_or_else(invalid)
}
fn pin(n:&Network,id:i64)->ResultOf<&Pin>{n.pins.get(&id).ok_or_else(||refuse(MSG_PIN_DOES_NOT_EXIST))}
fn pin_mut(n:&mut Network,id:i64)->ResultOf<&mut Pin>{n.pins.get_mut(&id).ok_or_else(||refuse(MSG_PIN_DOES_NOT_EXIST))}
fn kind(sde:&Sde,p:&Pin)->ResultOf<i32>{Ok(sde.planetary.pins.get(&p.type_id).ok_or_else(invalid)?.group_id)}
fn storage(sde:&Sde,p:&Pin)->bool {matches!(kind(sde,p),Ok(pi::GROUP_STORAGE|pi::GROUP_SPACEPORT|pi::GROUP_COMMAND_CENTER))}

pub(crate) fn notify_launches<E>(out:&mut Outbox<E>,owner:i64){out.notify_pilot(owner,"OnPILaunchesChange",vec![])}
pub(super) async fn dispatch(c:&mut Client,call:&Call<'_>)->Option<CallResult>{
    if call.service!="planetMgr" {return None}
    planet_mgr::dispatch(c,call).await
}

#[cfg(all(test,feature="tests-content"))]
mod tests;
