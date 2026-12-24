//! Upwell custody and timers for ui/services/structure/structureDeployment.py.
//! game.structures references a single game.items root; no services or core installation.
use super::Structure;
use crate::{Error, Executor};

pub async fn insert(tx:&impl Executor, r:&Structure)->Result<bool,Error>{
    Ok(tx.execute("INSERT INTO game.structures
        (structure_id,owner_corp_id,profile_id,solar_system_id,deployed_by,created_at,
         x,y,z,yaw,description,reinforce_weekday,reinforce_hour,state,timer_start,timer_end)
        VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16)
        ON CONFLICT (structure_id) DO NOTHING",
        &[&r.structure_id,&r.owner_corp_id,&r.profile_id,&r.solar_system_id,&r.deployed_by,&r.created_at,
          &r.x,&r.y,&r.z,&r.yaw,&r.description,&r.reinforce_weekday,&r.reinforce_hour,&r.state,&r.timer_start,&r.timer_end]).await? == 1)
}

pub async fn rename(tx:&impl Executor, r:&Structure)->Result<bool,Error>{
    Ok(tx.execute("UPDATE game.items SET name=$3 WHERE item_id=$1 AND owner_id=$2 AND singleton",
        &[&r.structure_id,&r.owner_corp_id,&r.name]).await? == 1)
}

/// Caller holds the installation and root locks through commit.
pub async fn save(tx:&impl Executor, r:&mut Structure)->Result<bool,Error>{
    let changed=tx.execute("UPDATE game.structures SET owner_corp_id=$3,profile_id=$4,
        description=$5,reinforce_weekday=$6,reinforce_hour=$7,state=$8,
        timer_start=$9,timer_end=$10,phase_generation=$11,unanchor_at=$12,
        unanchor_generation=$13,revision=revision+1 WHERE structure_id=$1 AND revision=$2",
        &[&r.structure_id,&r.revision,&r.owner_corp_id,&r.profile_id,&r.description,&r.reinforce_weekday,
          &r.reinforce_hour,&r.state,&r.timer_start,&r.timer_end,&r.phase_generation,&r.unanchor_at,&r.unanchor_generation]).await?;
    if changed==1 { r.revision+=1; }
    Ok(changed==1)
}

pub async fn empty(tx:&impl Executor,id:i64)->Result<bool,Error>{
    Ok(tx.query_opt("SELECT 1 FROM game.items WHERE location_id=$1 LIMIT 1", &[&id]).await?.is_none())
}

pub async fn package(tx:&impl Executor,r:&Structure,now:i64)->Result<bool,Error>{
    Ok(tx.execute("WITH removed AS (
        DELETE FROM game.structures s WHERE structure_id=$1 AND revision=$2 AND created_at=$3
        AND unanchor_generation=$4 AND unanchor_at=$5 AND unanchor_at <= $6
        AND state IN (102,110) AND core_item_id IS NULL
        AND NOT EXISTS (SELECT FROM game.items WHERE location_id=s.structure_id)
        AND EXISTS (SELECT FROM game.items root WHERE root.item_id=s.structure_id
            AND root.owner_id=s.owner_corp_id AND root.location_id=s.solar_system_id
            AND root.flag_id=0 AND root.singleton AND root.quantity=1 AND root.jump_clone_id IS NULL)
        RETURNING *)
        UPDATE game.items i SET singleton=false,name=NULL,x=s.x,y=s.y,z=s.z FROM removed s
        WHERE i.item_id=s.structure_id",
        &[&r.structure_id,&r.revision,&r.created_at,&r.unanchor_generation,&r.unanchor_at,&now]).await?==1)
}

pub async fn scoop(tx:&impl Executor,id:i64,owner:i64,system:i64,ship:i64,pilot:i64)->Result<bool,Error>{
    Ok(tx.execute("UPDATE game.items SET owner_id=$5,location_id=$4,flag_id=$6,x=NULL,y=NULL,z=NULL
        WHERE item_id=$1 AND owner_id=$2 AND location_id=$3 AND flag_id=0 AND NOT singleton AND quantity=1
        AND x IS NOT NULL AND y IS NOT NULL AND z IS NOT NULL AND jump_clone_id IS NULL
        AND NOT EXISTS (SELECT FROM game.structures WHERE structure_id=$1)",
        &[&id,&owner,&system,&ship,&pilot,&infinity_core::consts::FLAG_CARGO]).await?==1)
}
