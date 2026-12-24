//! structures/deployment.py: FindDeploymentConflict over live balls and warp-ins.
//! Refinery exceptions use only the corresponding moon's mining beacon.

use super::{Guard, System};
use crate::space::{dist, warpin::warp_in_point};
use anyhow::{Context, Result, ensure};
use infinity_core::{consts::*, vector::V3};

/// structures/deployment.py DEPLOY_DIST_MAX.
const MAX_OFFSET: f64 = 800_000.0;
/// structures/deployment.py MINIMUM_MOON_DISTANCE.
const MOON_RANGE: f64 = 4_000_000.0;
/// moonmining/const.py MAXIMUM_MINING_BEACON_DISTANCE.
const BEACON_RANGE: f64 = 250_000.0;
/// structures/deployment.py CATEGORY_DISTANCES for mobile objects.
const MOBILE: f64 = 5_000.0;
/// structures/deployment.py CATEGORY_DISTANCES for structures and celestials.
const FIXED: f64 = 1_000_000.0;
/// structures/deployment.py GROUP_DISTANCE for obstacles.
const OBSTACLE: f64 = 100_000.0;
/// structures/deployment.py GROUP_DISTANCE for NPC engineering complexes.
const NPC_RANGE: f64 = 2_000_000.0;
/// structures/deployment.py GROUP_DISTANCE for bridges and jammers.
const BRIDGE_RANGE: f64 = 500_000.0;
/// structures/deployment.py GROUP_DISTANCE for cyno beacons.
const CYNO_RANGE: f64 = 200_000.0;
/// structures/deployment.py GROUP_DISTANCE for infrastructure hubs.
const HUB_RANGE: f64 = 10_000_000.0;
/// inventorycommon.const.categoryCelestial.
const CELESTIAL: i32 = 2;
/// inventorycommon.const.categoryStation.
const STATION: i32 = 3;
/// inventorycommon.const.groupMoonMiningBeacon.
const MINING_BEACON: i32 = 1915;
/// inventorycommon.const.groupIndustrialSupportFacility.
const SUPPORT: i32 = 1978;
/// inventorycommon.const.groupStationConversionMonument.
const MONUMENT: i32 = 1998;
/// inventorycommon.const.groupLargeCollidableObject.
const COLLIDABLE: i32 = 226;
/// inventorycommon.const.groupEncounterSurveillanceSystem.
const ESS: i32 = 4079;
/// inventorycommon.const.groupControlBunker.
const BUNKER: i32 = 925;
/// inventorycommon.const.groupStructureNpcEngineeringComplex.
const NPC_COMPLEX: i32 = 1876;
/// inventorycommon.const.groupStructureJumpBridge.
const BRIDGE: i32 = 1408;
/// inventorycommon.const.groupStructureCynoJammer.
const JAMMER: i32 = 2016;
/// inventorycommon.const.groupStructureCynoBeacon.
const CYNO: i32 = 2017;
/// SDE group 1406, drilling platforms.
const REFINERY: i32 = 1406;

fn clearance(group: i32, category: i32) -> f64 {
    let range = match group {
        MINING_BEACON => 0.0,
        GROUP_BIOMASS | GROUP_WRECK | GROUP_CARGO_CONTAINER | GROUP_SPAWN_CONTAINER
        | GROUP_SECURE_CARGO_CONTAINER | GROUP_AUDIT_LOG_SECURE_CONTAINER
        | GROUP_FREIGHT_CONTAINER | SUPPORT => MOBILE,
        MONUMENT | COLLIDABLE => OBSTACLE,
        ESS | BUNKER => FIXED,
        NPC_COMPLEX => NPC_RANGE,
        BRIDGE | JAMMER => BRIDGE_RANGE,
        CYNO => CYNO_RANGE,
        GROUP_SOVEREIGNTY_HUB => HUB_RANGE,
        _ => match category {
            CATEGORY_SHIP | CATEGORY_ENTITY | CATEGORY_DRONE | CATEGORY_FIGHTER
            | CATEGORY_DEPLOYABLE | CATEGORY_ASTEROID => MOBILE,
            CELESTIAL | STATION | CATEGORY_ORBITAL | CATEGORY_SOVEREIGNTY_STRUCTURE
            | CATEGORY_STARBASE | CATEGORY_STRUCTURE => FIXED,
            _ => 0.0,
        },
    };
    // All admitted new hulls use the ordinary categoryStructure clearance.
    if category == CATEGORY_STRUCTURE { range.min(FIXED) } else { range }
}

fn pilot(s: &System, ship: i64, character: i64) -> Result<(V3, f64)> {
    let ball = s.pilot_ball(character).filter(|b| b.id == ship && !b.is_warping())
        .context("active non-warping pilot required")?;
    Ok((s.sample_position(ship).context("missing pilot position")?, f64::from(ball.radius)))
}

pub(super) struct Site {
    pub(super) point: V3,
    pub(super) radius: f64,
    pub(super) refinery: bool,
}

impl Site {
    pub(super) fn conflicts(&self, group: i32, category: i32, pos: V3, radius: f64, beacon: Option<V3>) -> bool {
        let minimum = clearance(group, category);
        if minimum == 0.0 { return false; }
        let distance = dist(self.point, pos);
        distance < minimum + self.radius + radius || (group == GROUP_MOON && radius > 0.0
            && distance < MOON_RANGE + self.radius + radius
            && !(self.refinery && beacon.is_some_and(|p| dist(self.point, p) < BEACON_RANGE)))
    }
}

impl Guard<'_> {
    pub(crate) async fn position(&self, ship: i64, character: i64, type_id: i64, dx: f64, dz: f64) -> Result<V3> {
        ensure!(dx.hypot(dz) <= MAX_OFFSET, "invalid structure offset");
        let ty = self.world.sde.structures.get(i32::try_from(type_id)?).context("unsupported structure")?;
        let (radius, refinery) = (ty.radius, ty.group_id == REFINERY);
        self.world.with(self.system, move |s| {
            let ([x, y, z], _) = pilot(s, ship, character)?;
            let point = [x + dx, y, z + dz];
            ensure!(point.into_iter().all(f64::is_finite), "invalid structure position");
            let site = Site { point, radius, refinery };
            let sde = s.sde().context("missing scene data")?;
            for ball in s.balls() {
                let Some(group) = sde.types.get(ball.type_id).and_then(|t| t.group_id) else { continue };
                let category = sde.types.group(group).and_then(|g| g.category_id).unwrap_or_default();
                let radius = f64::from(ball.radius);
                let pos = if ball.free { s.sample_position(ball.id).unwrap_or(ball.pos) } else { ball.pos };
                let beacon = if group == GROUP_MOON && refinery { sde.structures.mining_beacon(ball.id) } else { None };
                ensure!(!site.conflicts(group, category, pos, radius, beacon), "structure placement obstructed");
                if let Some(landing) = warp_in_point(ball.id, category, group, pos, radius) {
                    ensure!(!site.conflicts(group, category, landing, 0.0, None), "structure obstructs warp-in");
                }
            }
            Ok(point)
        }).await.context("structure system not running")?
    }

    pub(crate) async fn scoop_range(&self, ship: i64, character: i64, item: i64) -> Result<f64> {
        self.world.with(self.system, move |s| {
            let (pos, radius) = pilot(s, ship, character)?;
            ensure!(s.structures.resident.get(&item).is_some_and(|r| r.packaged), "not packaged");
            let target = s.ball(item).filter(|b| s.structure_clean(b)).context("missing structure package")?;
            Ok((dist(pos, target.pos) - radius - f64::from(target.radius)).max(0.0))
        }).await.context("structure system not running")?
    }
}
