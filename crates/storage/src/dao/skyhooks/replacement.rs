//! ship.Drop replacement. Lock the office before its slot, and retain the
//! slot through deletion of the empty old item. False aborts the transaction.
use crate::{Error, Executor, dao::customs::{Office, ANCHORED}};
use super::SkyhookRow;

/// Absence of a row isn't a lock. The subsequent unique insert is mandatory.
pub async fn matches(ex: &(impl Executor + ?Sized), planet: i64, expected: Option<i64>) -> Result<bool, Error> {
    let slot = ex.query_opt("SELECT item_id FROM game.planet_orbitals WHERE planet_id=$1
        AND kind='customs' AND item_id=$2 FOR UPDATE", &[&planet, &expected]).await?;
    if expected.is_some() != slot.is_some() { return Ok(false); }
    Ok(ex.query_opt("SELECT 1 WHERE NOT EXISTS (SELECT FROM game.customs_offices
        WHERE planet_id=$1 AND item_id IS DISTINCT FROM $2)
        AND NOT EXISTS (SELECT FROM game.skyhooks WHERE planet_id=$1 AND state <> 'destroyed')
        AND NOT EXISTS (SELECT FROM game.planet_orbitals WHERE planet_id=$1 AND item_id IS DISTINCT FROM $2)",
        &[&planet, &expected]).await?.is_some())
}

pub async fn replace(ex: &(impl Executor + ?Sized), old: &Office, new: &SkyhookRow) -> Result<bool, Error> {
    if ex.execute("UPDATE game.planet_orbitals SET item_id=$1, kind='skyhook'
        WHERE planet_id=$2 AND item_id=$3 AND kind='customs'",
        &[&new.item_id, &new.planet_id, &old.item_id]).await? != 1 { return Ok(false); }
    super::state::create(ex, new).await?;
    Ok(true)
}

/// Anchored offices have no deadline to cancel. Do not release the new slot
/// or cascade away any unexpected cargo, including gantry materials.
pub async fn retire(ex: &(impl Executor + ?Sized), old: &Office) -> Result<bool, Error> {
    if ex.execute("DELETE FROM game.customs_offices WHERE item_id=$1 AND generation=$2
        AND state=$3 AND due IS NULL", &[&old.item_id, &old.generation, &ANCHORED]).await? != 1 {
        return Ok(false);
    }
    Ok(ex.execute("DELETE FROM game.items WHERE item_id=$1 AND type_id=$2 AND owner_id=$3
        AND location_id=$4 AND singleton AND quantity=1 AND flag_id=0
        AND NOT EXISTS (SELECT FROM game.items WHERE location_id=$1)",
        &[&old.item_id, &old.type_id, &old.owner_id, &old.system_id]).await? == 1)
}
