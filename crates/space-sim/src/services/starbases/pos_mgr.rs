//! Tower management wire contracts (moonmining.py) and dogmaLM effects.
//! Access switches never change the real owning corporation. A harmonic is
//! public projection state, not the stored password verifier.
use super::*;
use infinity_service::values::{keyval,row,rowset,value_field};

const FLAGS:[&str;4]=["anchor","unanchor","online","offline"];
const USAGE:[&str;4]=["structureID","viewput","viewputtake","use"];
const SENTRY:[&str;5]=["standing","status","statusDrop","war","standingOwnerID"];
#[derive(Clone,Serialize,Deserialize)]
pub(super) struct Verifier {version:u8,salt:[u8;16],digest:[u8;32]}
impl Verifier {
    pub(super) fn matches(self,password:&str)->bool {
        self.version==1 && self.digest==derive(password,&self.salt)
    }
}
fn derive(text:&str,salt:&[u8;16])->[u8;32]{
    pbkdf2::pbkdf2_hmac_array::<sha2::Sha256,32>(text.as_bytes(),salt,600_000)
}
pub(super) async fn verifier(ex:&(impl Executor+?Sized),id:i64)->Result<Option<(i64,Verifier)>,CallError>{
    let Some(r)=store::get(ex,id,false).await? else{return Ok(None)};
    let settings=Settings::load(&r)?;
    if settings.field_id.is_none(){return Ok(None);}
    Ok(settings.verifier.map(|v|(settings.password_generation,v)))
}
#[derive(Serialize,Deserialize)]
pub(super) struct Settings {
    pub flags:[i64;4],standing:Option<f64>,status:Option<f64>,drop:bool,war:bool,alliance:bool,
    pub field_id:Option<i64>,pub field_started_ms:Option<i64>,pub alert_ms:Option<i64>,
    #[serde(default)] pub password_generation:i64,
    #[serde(default="full")] pub hp:[f64;3],
    pub reinforced_until:Option<i64>,pub fuel_due:Option<i64>,
    calendar:bool,pub notifications:bool,pub alerts:[Option<i64>;2],
    verifier:Option<Verifier>,pub harmonic:i64,pub allow_corp:bool,pub allow_alliance:bool,
}
fn full()->[f64;3]{[1.0;3]}
impl Default for Settings {
    fn default()->Self{Self{flags:[0;4],standing:None,status:None,drop:false,war:false,alliance:false,
        field_id:None,field_started_ms:None,alert_ms:None,password_generation:0,hp:full(),reinforced_until:None,fuel_due:None,
        calendar:false,notifications:true,alerts:[None;2],verifier:None,harmonic:-1,allow_corp:false,allow_alliance:false}}
}
impl Settings {
    pub(super) fn load(r:&Tower)->Result<Self,CallError>{serde_json::from_str(&r.settings).map_err(db_err)}
    pub(super) fn needs_field(&self,r:&Tower)->bool {
        matches!(r.phase.as_str(),"online"|"reinforced") && (self.verifier.is_some() || self.allow_corp || (self.allow_alliance && r.alliance_id.is_some()))
    }
    pub(super) async fn sync_field(&mut self,ex:&(impl Executor+?Sized),r:&Tower)->Result<(),CallError>{
        if !self.needs_field(r){
            self.field_id=None;
            self.field_started_ms=None;
        }else if self.field_id.is_none(){
            self.field_id=Some(dao::items::npc_loot::reserve_ids(ex,1).await?.pop().ok_or_else(invalid)?);
            self.field_started_ms=Some(now_ms());
            self.password_generation=r.version;
            if self.harmonic<=0 {self.harmonic=harmonic(self.harmonic)?;}
        }
        Ok(())
    }
    pub(super) fn permissions(&self,children:&[store::facilities::Facility])->Value{
        let flags=FLAGS.into_iter().zip(self.flags).map(|(k,v)|(Value::str(k),Value::Int(v))).collect();
        let rows=children.iter().map(|f|{
            let [a,b,c]=f.usage;
            vec![Value::Int(f.item_id),Value::Int(a),Value::Int(b),Value::Int(c)]
        }).collect();
        Value::tuple([Value::Dict(flags),rowset(&USAGE,rows)])
    }
    pub(super) fn sentry(&self,r:&Tower)->Value{
        let owner=if self.alliance {r.alliance_id.unwrap_or(r.corp_id)}else{r.corp_id};
        row(Value::list(SENTRY.into_iter().map(Value::str)),vec![self.standing.map_or(Value::None,Value::Float),self.status.map_or(Value::None,Value::Float),Value::Bool(self.drop),Value::Bool(self.war),Value::Int(owner)])
    }
}
pub(crate) fn handles(method:&str)->bool {
    matches!(method,"AssumeStructureControl"|"RelinquishStructureControl"|"GetControlTowers"|"GetMoonForTower"|"GetConsumptionFactor"|"GetStarbasePermissions"|"SetStarbasePermissions"|"GetTowerSentrySettings"|"SetTowerSentrySettings"|"GetTowerNotificationSettings"|"SetTowerNotifications"|"SetTowerPassword"|"AnchorStructure")
}
fn boolean(v:&Value)->Result<bool,CallError>{match v{Value::Bool(b)=>Ok(*b),Value::Int(0)=>Ok(false),Value::Int(1)=>Ok(true),_=>Err(invalid())}}
fn threshold(v:&Value)->Result<Option<f64>,CallError>{
    let n=match v {Value::None=>return Ok(None),Value::Int(n)=>*n as f64,Value::Float(n)=>*n,_=>return Err(invalid())};
    require((-10.0..=10.0).contains(&n))?;Ok(Some(n))
}
type Usage=std::collections::BTreeMap<i64,[i64;3]>;
async fn attached(ex:&(impl Executor+?Sized),id:i64)->Result<Vec<store::facilities::Facility>,CallError>{
    let mut rows=store::facilities::children(ex,id).await?;
    rows.retain(|f|matches!(f.phase.as_str(),"anchored"|"onlining"|"online"));
    Ok(rows)
}
pub(super) fn permissions(flags:&Value,usage:&Value)->Result<([i64;4],Usage),CallError>{
    let rows=value_field(usage,"lines").unwrap_or(usage);
    let Value::List(rows)=rows else{return Err(invalid())};
    let mut table=Usage::new();
    for row in rows {
        let [Value::Int(id),Value::Int(a @ 0..=3),Value::Int(b @ 0..=3),Value::Int(c @ 0..=3)]=row.items().ok_or_else(invalid)? else{return Err(invalid())};
        require(*id>0 && table.insert(*id,[*a,*b,*c]).is_none())?;
    }
    require(matches!(flags,Value::Dict(d) if d.len()==FLAGS.len()))?;
    let mut result=[0;4];
    for (i,key) in FLAGS.iter().enumerate(){
        let Value::Int(n @ 0..=3)=flags.get(key).ok_or_else(invalid)? else{return Err(invalid())};
        result[i]=*n;
    }
    Ok((result,table))
}
async fn password(v:&Value,old:i64)->Result<(Verifier,i64),CallError>{
    let text=v.as_text().ok_or_else(invalid)?.into_owned();
    require((1..=50).contains(&text.chars().count()))?;
    let mut salt=[0u8;16];getrandom::fill(&mut salt).map_err(|_|invalid())?;
    let code=harmonic(old)?;
    let digest=tokio::task::spawn_blocking(move ||derive(&text,&salt)).await.map_err(db_err)?;
    Ok((Verifier{version:1,salt,digest},code))
}
fn harmonic(old:i64)->Result<i64,CallError>{
    loop {
        let mut bytes=[0;4];getrandom::fill(&mut bytes).map_err(|_|invalid())?;
        let n=i64::from(i32::from_le_bytes(bytes)&i32::MAX);
        if n!=0 && n!=old {return Ok(n);}
    }
}
#[derive(Clone)]
enum Command {
    Anchor(i64,[f64;3]),Unanchor,Online,Offline,Moon,Factor,Permissions,Sentry,Notifications,
    SetFlags(([i64;4],Usage)),SetSentry(Option<f64>,Option<f64>,bool,bool,bool),SetNotices(bool,bool),
    Password(Option<(Verifier,i64)>,Option<(bool,bool)>),
}
pub(crate) async fn dispatch(c:&mut Client,call:&Call<'_>)->CallResult {
    require(call.service=="posMgr" && (matches!(call.kwargs,Value::None)||matches!(call.kwargs,Value::Dict(v) if v.is_empty())))?;
    let who=Identity::from_session(&c.session);
    require(who.char_id>0)?;
    if call.method=="GetControlTowers" {
        require(!call.bound && call.args.is_empty() && corporation::has(&c.db,who.char_id,who.corp_id,CONFIG).await?)?;
        let rows=store::occupied(&c.db,who.corp_id).await?;
        return Ok(Value::list(rows.iter().map(|r|Value::tuple([Value::Int(r.type_id.into()),Value::Int(r.item_id),Value::Int(r.system_id)]))));
    }
    require(call.bound && matches!(call.bind_params,Some(Value::Int(id)) if Some(*id)==c.session.int("solarsystemid")))?;
    let [Value::Int(id),args @ ..]=call.args else{return Err(invalid())};
    if matches!(call.method,"AssumeStructureControl"|"RelinquishStructureControl") {
        require(args.is_empty())?;
        return control::lease(c,*id,call.method=="AssumeStructureControl").await;
    }
    let Some(r)=store::get(&c.db,*id,false).await? else {
        require(call.method=="AnchorStructure")?;
        return facilities::anchor(c,*id,args).await;
    };
    let access=Access::sample(c,&r,false).await?;
    let cmd=match (call.method,args){
        ("GetMoonForTower",[])=>Command::Moon,
        ("GetConsumptionFactor",[])=>Command::Factor,
        ("GetStarbasePermissions",[])=>Command::Permissions,
        ("GetTowerSentrySettings",[])=>Command::Sentry,
        ("GetTowerNotificationSettings",[])=>Command::Notifications,
        ("SetStarbasePermissions",[flags,usage])=>Command::SetFlags(permissions(flags,usage)?),
        ("SetTowerSentrySettings",[a,b,d,w,u])=>Command::SetSentry(threshold(a)?,threshold(b)?,boolean(d)?,boolean(w)?,boolean(u)?),
        ("SetTowerNotifications",[a,b])=>Command::SetNotices(boolean(a)?,boolean(b)?),
        ("SetTowerPassword",[v,rest @ ..])=>{
            let switches=match rest {[]=>None,[a,b]=>Some((boolean(a)?,boolean(b)?)),_=>return Err(invalid())};
            require(corporation::has(&c.db,who.char_id,r.corp_id,CONFIG).await?)?;
            let record=if switches.is_some() && matches!(v,Value::Bool(false)){None}else{Some(password(v,Settings::load(&r)?.harmonic).await?)};
            Command::Password(record,switches)
        }
        ("AnchorStructure",[Value::Tuple(v)]) if v.len()==3 && v.iter().all(|n|matches!(n,Value::Int(0)|Value::Float(0.0)))=>{
            let spec=c.sde.starbases.deployable(r.type_id).ok_or_else(invalid)?;
            let (moon,position)=deployment::target(c,access,spec).await?;
            Command::Anchor(moon,position)
        }
        _=>return Err(invalid()),
    };
    execute(c,access,cmd).await
}

pub(crate) async fn dogma(c:&mut Client,call:&Call<'_>)->Option<CallResult>{
    let [Value::Int(id),Value::Int(effect),..]=call.args else{return None};
    if !matches!(*effect,901|1022|1023){return None;}
    let r=match store::get(&c.db,*id,false).await {Ok(Some(r))=>r,Ok(None)=>return facilities::dogma(c,call).await,Err(e)=>return Some(Err(e.into()))};
    let cmd=match (call.method,*effect,call.args.len(),call.bound){
        ("Activate",901,2,true)=>Command::Online,("Deactivate",901,2,true)=>Command::Offline,
        ("Activate",1023,2,true)=>Command::Unanchor,_=>return Some(Err(invalid())),
    };
    Some(async {let access=Access::sample(c,&r,false).await?;execute(c,access,cmd).await}.await)
}
async fn execute(c:&Client,access:Access,cmd:Command)->CallResult{
    use Command::*;
    let role=if matches!(cmd,Moon|Factor|Notifications){FUEL}else{CONFIG};
    let sde=c.sde.clone();let world=c.world.clone();
    let (value,projection)=c.db.transaction(|tx,out:&mut Outbox|{
        let (cmd,sde)=(cmd.clone(),sde.clone());
        Box::pin(async move {
            let mut r=access.lock(tx,role).await?;
            let spec=sde.starbases.deployable(r.type_id).ok_or_else(invalid)?;
            let mut settings=Settings::load(&r)?;
            let now=now_ms();
            let settled=fuel::settle(tx,out,&sde,&mut r,&mut settings,now).await?;
            require(matches!(cmd,Anchor(..)) || r.moon_id.is_some())?;
            require(r.phase!="reinforced" || matches!(cmd,Moon|Factor|Permissions|Sentry|Notifications))?;
            let result=match cmd {
                Moon=>Some(Value::tuple([Value::Int(r.moon_id.ok_or_else(invalid)?),Value::None])),
                Factor=>Some(Value::Float(fuel::factor(tx,&r).await?)),
                Permissions=>Some(settings.permissions(&attached(tx,r.item_id).await?)),Sentry=>Some(settings.sentry(&r)),
                Notifications=>Some(keyval([("showInCalendar",Value::Bool(settings.calendar)),("sendFuelNotifications",Value::Bool(settings.notifications))])),
                Anchor(moon,position)=>{deployment::anchor(tx,&sde,&mut r,spec,moon,position,now).await?;None}
                Unanchor=>{
                    require(store::facilities::children(tx,r.item_id).await?.is_empty())?;
                    require(r.phase=="anchored" && dao::items::loading::load_items(tx,ItemQuery::Location(r.item_id)).await?.is_empty())?;
                    transition(&mut r,"unanchoring",Some(now),Some(now+spec.unanchoring_ms));None
                }
                Online=>{require(r.phase=="anchored")?;fuel::preflight(tx,&sde,&r,spec).await?;
                    transition(&mut r,"onlining",Some(now),Some(now+spec.onlining_ms));None}
                Offline=>{require(r.phase=="online")?;transition(&mut r,"anchored",None,None);None}
                SetFlags((flags,usage))=>{
                    let children=attached(tx,r.item_id).await?;
                    require(children.len()==usage.len())?;
                    for child in children {
                        let values=*usage.get(&child.item_id).ok_or_else(invalid)?;
                        if values!=child.usage {require(store::facilities::set_usage(tx,&child,values).await?)?;}
                    }
                    settings.flags=flags;None
                }
                SetSentry(a,b,d,w,u)=>{
                    require(!u || r.alliance_id.is_some())?;
                    settings.standing=a;settings.status=b;settings.drop=d;settings.war=w;settings.alliance=u;None
                }
                SetNotices(a,b)=>{settings.calendar=a;settings.notifications=b;None}
                Password(record,switches)=>{
                    if let Some((hash,code))=record {settings.password_generation=r.version;settings.verifier=Some(hash);settings.harmonic=code;}
                    if let Some((corp,alliance))=switches {settings.allow_corp=corp;settings.allow_alliance=alliance;}
                    None
                }
            };
            let projection=if settled || result.is_none() {Some(save(tx,&mut r,&mut settings).await?)}else{None};
            Ok((result.unwrap_or(Value::None),projection))
        })
    },|result,out|async move {dispatch_world(result,out,&world)}).await?;
    if let Some(change)=projection {change.project(&c.world,false).await;}
    Ok(value)
}
