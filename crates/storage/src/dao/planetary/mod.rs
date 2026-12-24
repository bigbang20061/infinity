//! Durable colony state for eve/common/script/planet/colonyData.py.
//! game.pi_* stores typed networks, pressure history and launches. No simulation or SDE reads.
use std::collections::BTreeMap;
use serde::{Deserialize,Serialize};
pub mod launch;
pub mod network;
pub mod save;

/// Test fixtures only: normal abandonment deliberately preserves pressure history.
#[cfg(feature = "test-faults")]
pub async fn cleanup_program(ex: &(impl crate::Executor + ?Sized), planet: i64, program: i64) -> Result<(), crate::Error> {
    ex.execute("DELETE FROM game.pi_depletions WHERE planet_id=$1 AND program_id=$2", &[&planet, &program]).await?;
    Ok(())
}

pub type Goods=BTreeMap<i32,i64>;
pub type Heads=BTreeMap<i32,Point>;
#[derive(Clone,Copy,Default,Debug,PartialEq,Deserialize,Serialize)]
pub struct Point {pub latitude:f64,pub longitude:f64}
#[derive(Clone,Copy,Debug,PartialEq,Deserialize,Serialize)]
pub struct Program {
 pub program_id:i64,pub resource_type_id:i32,pub cycle_time:i64,pub qty_per_cycle:i64,
 pub install_time:i64,pub expiry_time:i64,pub head_radius:f64,
}
#[derive(Clone,Default,Debug,PartialEq,Deserialize,Serialize)]
pub struct Pin {
 pub pin_id:i64,pub type_id:i32,pub is_cc:bool,
 #[serde(flatten)] pub point:Point,
 pub active:bool,pub last_run_time:Option<i64>,pub last_launch_time:Option<i64>,
 pub schematic_id:Option<i32>,pub has_received_inputs:bool,pub received_inputs_last_cycle:bool,
 pub contents:Goods,pub heads:Heads,pub program:Option<Program>,
}
#[derive(Clone,Debug,PartialEq,Deserialize,Serialize)]
pub struct Route {pub route_id:i64,pub path:Vec<i64>,pub commodity_type_id:i32,pub quantity:i64}
#[derive(Clone,Default,Debug,PartialEq)]
pub struct Network {
 pub owner:i64,pub planet:i64,pub level:i64,pub time:i64,pub revision:i64,
 pub pins:BTreeMap<i64,Pin>,pub links:BTreeMap<(i64,i64),i64>,pub routes:BTreeMap<i64,Route>,
}
