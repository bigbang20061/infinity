//! Personal inventory endpoints for importExportUI.py. A skyhook is not an
//! anchored office: its component and live actor must both admit the pilot.
use super::{invalid, manage, require};
use crate::{client::Client, space::World};
use infinity_service::{call::CallError, identity::Identity};
use infinity_storage::{Executor,dao::{characters,customs::{self,Office,GANTRY,ANCHORED},skyhooks}};

#[derive(Clone,Copy,PartialEq)]
pub(super) enum Kind {
    Office { generation:i64, state:i32 },
    Skyhook,
}

#[derive(Clone,Copy,PartialEq)]
pub(super) struct Endpoint {
    pub kind:Kind,
    pub item_id:i64,
    pub owner_id:i64,
    pub system_id:i64,
    pub planet_id:i64,
    pub type_id:i32,
}
impl From<Office> for Endpoint {
    fn from(o:Office)->Self {
        Self { kind:Kind::Office{generation:o.generation,state:o.state},item_id:o.item_id,
            owner_id:o.owner_id,system_id:o.system_id,planet_id:o.planet_id,type_id:o.type_id }
    }
}
impl Endpoint {
    pub(super) fn skyhook(row:skyhooks::SkyhookRow)->Result<Self,CallError>{
        require(row.active)?;
        Ok(Self { kind:Kind::Skyhook,item_id:row.item_id,owner_id:row.corporation_id,
            system_id:row.system_id,planet_id:row.planet_id,
            type_id:infinity_sde::space_components::skyhooks::TYPE_SKYHOOK })
    }
    pub(super) async fn find(c:&Client,id:i64)->Result<Option<Self>,CallError>{
        use customs::bays::Root;
        Ok(match customs::bays::root(&c.db,id).await? {
            None=>None,
            Some(Root::Office(o))=>Some(o.into()),
            Some(Root::Skyhook{item_id,planet_id,system_id,owner_id,active})=>{
                require(active && item_id==id)?;
                Some(Self{kind:Kind::Skyhook,item_id,owner_id,system_id,planet_id,
                    type_id:infinity_sde::space_components::skyhooks::TYPE_SKYHOOK})
            }
        })
    }
    async fn admit(self,tx:&impl Executor,me:Identity)->Result<(),CallError>{
        require(me.char_id>0 && me.system_id==Some(self.system_id))?;
        if self.type_id==GANTRY {manage(tx,me.char_id,self.owner_id).await?;}
        Ok(())
    }
    pub(super) async fn visible(self,world:&std::sync::Arc<World>,me:Identity)->Result<(),CallError>{
        if self.kind==Kind::Skyhook {
            let ship=me.ship_id.ok_or_else(invalid)?;
            require(me.station_id.is_none() && me.system_id==Some(self.system_id) && me.char_id>0)?;
            require(world.with(self.system_id,move|s|s.skyhook_pi_access(me.char_id,ship,self.item_id,None)).await==Some(true))?;
        }
        Ok(())
    }
    pub(super) async fn view(self,c:&Client,me:Identity)->Result<(),CallError>{
        self.admit(&c.db,me).await?;
        self.visible(&c.world,me).await
    }
    pub(super) async fn locked(self,tx:&impl Executor,me:Identity)->Result<Self,CallError>{
        let pilot=characters::ship::current(tx,me.char_id).await?.ok_or_else(invalid)?;
        require(pilot.system==Some(self.system_id))?;
        let current=match self.kind {
            Kind::Office{state:ANCHORED,..}=>customs::lock(tx,self.item_id).await?.ok_or_else(invalid)?.into(),
            Kind::Office{..}=>return Err(invalid()),
            Kind::Skyhook=>{
                require(pilot.station.is_none() && pilot.ship==me.ship_id && pilot.ship.is_some())?;
                Self::skyhook(skyhooks::lock(tx,self.item_id).await?.ok_or_else(invalid)?)?
            }
        };
        require(current==self)?;
        current.admit(tx,me).await?;
        Ok(current)
    }
}
