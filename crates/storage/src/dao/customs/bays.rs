//! Guarded whole-stack transfers between active cargo and orbital bays.
//! Splits and merges use items::quantities and items::transfers instead.
use crate::{Error,Executor,dao::items::loading::Item};

/// One lookup even for unrelated inventories. Match silos explicitly so
/// GetInventoryFromId cannot fall through to the unrestricted bind path.
pub enum Root {
    Office(super::Office),
    Skyhook { item_id:i64, planet_id:i64, system_id:i64, owner_id:i64, active:bool },
}
impl Root {
    fn from_row(r:&tokio_postgres::Row)->Self {
        match r.get::<_,Option<bool>>("active") {
            None=>Self::Office(super::Office::from_row(r)),
            Some(active)=>Self::Skyhook{item_id:r.get("item_id"),planet_id:r.get("planet_id"),
                system_id:r.get("system_id"),owner_id:r.get("owner_id"),active},
        }
    }
}
pub async fn root(ex:&impl Executor,id:i64)->Result<Option<Root>,Error>{
    Ok(ex.query_opt("SELECT item_id,planet_id,system_id,owner_id,type_id,state,due,generation,
          updated_at,x,y,z,NULL::boolean AS active FROM game.customs_offices WHERE item_id=$1
        UNION ALL
        SELECT item_id,planet_id,system_id,corporation_id,NULL,NULL,NULL,NULL,NULL,NULL,NULL,NULL,active
          FROM game.skyhooks WHERE item_id=$1 OR silo_id=$1",&[&id]).await?.as_ref().map(Root::from_row))
}

pub async fn relocate(ex:&impl Executor,row:&Item,owner:i64,location:i64,flag:i32)->Result<bool,Error>{
    Ok(ex.execute("UPDATE game.items SET owner_id=$7,location_id=$8,flag_id=$9
        WHERE item_id=$1 AND owner_id=$2 AND location_id=$3 AND flag_id=$4
          AND type_id=$5 AND quantity=$6 AND NOT singleton AND jump_clone_id IS NULL",
        &[&row.item_id,&row.owner_id,&row.location_id,&row.flag_id,&row.type_id,&row.quantity,
          &owner,&location,&flag]).await?==1)
}
