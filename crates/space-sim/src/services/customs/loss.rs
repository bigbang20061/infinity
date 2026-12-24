//! Preserve private invCache.py hangar stacks in game.items on orbital loss or
//! replacement. The caller locks the orbital and handles non-private cargo.
use super::*;
use infinity_core::consts::{FLAG_HANGAR,IX_LOCATION_ID};
use infinity_service::items::notify_owner_item_change;
use std::collections::BTreeMap;

pub(crate) async fn destroy(tx:&impl Executor,out:&mut Outbox,sde:&Sde,id:i64)->Result<(),CallError>{
    let row=store::lock(tx,id).await?.ok_or_else(invalid)?;
    require(matches!(row.type_id,GANTRY|POCO) && row.state!=REINFORCED)?;
    jobs::cancel(tx,&row).await?;
    move_private(tx,out,sde,id,None).await?;
    require(store::remove(tx,&row).await?)
}

/// Move intact stacks in item ID order, without applying deposit limits. Read
/// raw rows so a missing static type cannot silently omit a stack on deletion.
pub(crate) async fn move_private<X:Send>(
    tx:&(impl Executor+?Sized),out:&mut Outbox<X>,sde:&Sde,id:i64,replacement:Option<i64>,
)->Result<(),CallError>{
    let mut homes=BTreeMap::new();
    for row in dao::items::loading::load_items(tx,ItemQuery::LocationFlags(id,&[FLAG_HANGAR])).await? {
        let mut item=infinity_service::items::enrich_item(sde,row).ok_or_else(invalid)?;
        let owner=item.owner_id;
        let destination=match replacement.or_else(||homes.get(&owner).copied()) {
            Some(id)=>id,
            None=>{
                let home=dao::characters::social::home_station_id(tx,owner).await?
                    .filter(|&v|sde.map.station(v).is_some()).ok_or_else(invalid)?;
                homes.insert(owner,home);
                home
            }
        };
        require(dao::starbases::relocate(tx,&item,owner,destination,FLAG_HANGAR).await?)?;
        item.location_id=destination;
        notify_owner_item_change(out,&item,owner,[(IX_LOCATION_ID,Value::Int(id))]);
    }
    Ok(())
}
