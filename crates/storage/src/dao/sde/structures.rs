//! Startup reads for structureDeployment.py and eveuniverse/solar_systems.py.
//! Project category bans and moon beacon coordinates, not whole solar system documents.
use crate::{Error, Executor};
use infinity_sde::rows::space_components::ComponentRow;

pub async fn components(ex: &(impl Executor + ?Sized), ids: &[i32]) -> Result<Vec<ComponentRow>, Error> {
    let keys: Vec<_> = ids.iter().map(i32::to_string).collect();
    let rows = ex.query(
        "SELECT key, data::text AS data FROM sde_native.spacecomponentsbytype WHERE key = ANY($1::text[])",
        &[&keys],
    ).await?;
    Ok(rows.iter().map(|r| ComponentRow { key: r.get("key"), data: r.get("data") }).collect())
}

pub async fn blocked_systems(ex: &(impl Executor + ?Sized), category: i32) -> Result<Vec<Option<i32>>, Error> {
    let rows = ex.query(
        "SELECT key::integer AS system_id FROM sde_native.solarsystemcontent
         WHERE data->'disallowedAnchorCategories' @> jsonb_build_array($1::integer)",
        &[&category],
    ).await?;
    Ok(rows.iter().map(|r| r.get("system_id")).collect())
}

/// moonmining/miningBeacons.py reads the beacon position, not the moon centre.
pub async fn mining_beacons(ex: &(impl Executor + ?Sized)) -> Result<Vec<(i64, [f64; 3])>, Error> {
    let rows = ex.query(
        "SELECT moon.key::bigint AS moon_id,
                (moon.value #>> '{miningBeacon,position,0}')::float8 AS x,
                (moon.value #>> '{miningBeacon,position,1}')::float8 AS y,
                (moon.value #>> '{miningBeacon,position,2}')::float8 AS z
         FROM sde_native.solarsystemcontent AS s
         CROSS JOIN LATERAL jsonb_each(s.data->'planets') AS planet
         CROSS JOIN LATERAL jsonb_each(planet.value->'moons') AS moon
         WHERE moon.value ? 'miningBeacon'",
        &[],
    ).await?;
    rows.into_iter().map(|r| {
        Ok((r.try_get("moon_id")?, [r.try_get("x")?, r.try_get("y")?, r.try_get("z")?]))
    }).collect()
}
