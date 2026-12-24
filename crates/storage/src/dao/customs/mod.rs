//! Persistent orbits for entityConst.py and orbitalConfiguration.py. Transactions
//! and projections belong to callers. No skyhook replacement or ACL here.
use crate::{Error,Executor};
use tokio_postgres::Row;
pub mod bays;
mod lifecycle;
pub use lifecycle::*;

// SDE types and entityConst orbitalState values.
pub const GANTRY:i32=3962;
pub const POCO:i32=2233;
pub const INTERBUS:i32=4318;
pub const INTERBUS_OWNER:i64=1000148;
pub const ANCHORING:i32=-6;
pub const UPGRADING:i32=-5;
pub const ANCHORED:i32=-4;
pub const UNANCHORING:i32=-3;
pub const FREE:i32=-2;
pub const REINFORCED:i32=12;

#[derive(Clone,Copy,Debug,PartialEq)]
pub struct Office {
    pub item_id:i64, pub planet_id:i64, pub system_id:i64, pub owner_id:i64,
    pub type_id:i32, pub state:i32, pub due:Option<i64>, pub generation:i64,
    pub updated_at:i64, pub x:f64, pub y:f64, pub z:f64,
}
impl Office {
    fn from_row(r:&Row)->Self {
        Self {item_id:r.get("item_id"),planet_id:r.get("planet_id"),system_id:r.get("system_id"),
            owner_id:r.get("owner_id"),type_id:r.get("type_id"),state:r.get("state"),due:r.get("due"),
            generation:r.get("generation"),updated_at:r.get("updated_at"),x:r.get("x"),y:r.get("y"),z:r.get("z")}
    }
}

#[derive(Clone,Copy,Debug,PartialEq)]
pub struct Settings {
    pub hour:i32, pub rates:[Option<f64>;7], pub standing:f64,
    pub allow_alliance:bool, pub allow_standings:bool,
}
impl Settings {
    fn from_row(r:&Row)->Self {
        let rates:Vec<Option<f64>>=r.get("rates");
        Self {hour:r.get("reinforce_hour"), rates:rates.try_into().expect("customs_settings cardinality constraint"),
            standing:r.get("standing"),allow_alliance:r.get("allow_alliance"),allow_standings:r.get("allow_standings")}
    }
}
const SETTINGS:&str="SELECT reinforce_hour,rates,standing,allow_alliance,allow_standings
        FROM game.customs_settings WHERE item_id=$1";
pub async fn settings(ex:&(impl Executor+?Sized),id:i64)->Result<Settings,Error>{
    Ok(Settings::from_row(&ex.query_one(SETTINGS,&[&id]).await?))
}
/// A gantry need not have settings when replaced.
pub async fn optional_settings(ex:&(impl Executor+?Sized),id:i64)->Result<Option<Settings>,Error>{
    Ok(ex.query_opt(SETTINGS,&[&id]).await?.as_ref().map(Settings::from_row))
}
pub async fn configure(ex:&(impl Executor+?Sized),id:i64,s:&Settings)->Result<bool,Error>{
    Ok(ex.execute("INSERT INTO game.customs_settings (item_id,reinforce_hour,rates,standing,allow_alliance,allow_standings)
        SELECT item_id,$2,$3,$4,$5,$6 FROM game.customs_offices WHERE item_id=$1 AND type_id=$7
        ON CONFLICT (item_id) DO UPDATE SET reinforce_hour=$2,rates=$3,standing=$4,allow_alliance=$5,allow_standings=$6",
        &[&id,&s.hour,&&s.rates[..],&s.standing,&s.allow_alliance,&s.allow_standings,&POCO]).await?==1)
}
