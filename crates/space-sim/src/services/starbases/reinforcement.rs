//! Server policy for the 25% shield crossing and TowerAlertMsg (notificationUtil.py).
//! Actor samples are remaining fractions. Only edge events and dirty checkpoints
//! reach storage; a zero aggressor denotes a checkpoint, not a combat event.
use super::*;
use std::collections::BTreeMap;

const HOUR: i64 = 3_600_000;
pub(crate) const ALERT_INTERVAL: i64 = 15 * 60_000;
/// SDE controltowerresources: Strontium Clathrates.
pub(super) const STRONTIUM: i32 = 16275;

#[derive(Clone, Copy)]
pub(crate) struct TowerHit {
    pub item_id: i64,
    pub version: i64,
    pub before: [f64; 3],
    pub after: [f64; 3],
    pub aggressor: i64,
    pub corp: i64,
    pub alliance: Option<i64>,
    pub ship: Option<i32>,
    pub weapon: Option<i32>,
}


async fn enter(ex: &(impl Executor + ?Sized), out: &mut Outbox, sde: &Sde, r: &mut Tower,
    settings: &mut Settings, now: i64) -> Result<bool, CallError> {
    let spec = sde.starbases.deployable(r.type_id).ok_or_else(invalid)?;
    let resource = spec.resources.iter().find(|v| v.purpose == 4 && v.type_id == STRONTIUM).ok_or_else(invalid)?;
    let units = i64::from(resource.quantity);
    let volume = infinity_service::item_volume::item_volume(sde, STRONTIUM, false, 1, None)?;
    require(volume > 0.0 && units > 0)?;
    let mut items = fuel::inventory(ex, sde, r).await?;
    items.retain(|i| fuel::usable(i,r) && i.flag_id == SECONDARY && i.type_id == STRONTIUM);
    let mut stock = 0_i64;
    for item in &items {
        stock = stock.checked_add(item.quantity).ok_or_else(invalid)?;
    }
    let cycles = stock.min((spec.strontium_capacity / volume).floor() as i64) / units;
    if cycles == 0 { return Ok(false); }
    let changes = fuel::plan(&items, &BTreeMap::from([(STRONTIUM, units)]), cycles, SECONDARY)?;
    let recipients = audience(ex, r.corp_id).await?;
    fuel::burn(ex, out, &items, &changes, &recipients).await?;
    let end = now + HOUR * cycles;
    let next = r.due_ms.ok_or_else(invalid)?;
    settings.fuel_due = Some(next);
    settings.reinforced_until = Some(end);
    transition(r, "reinforced", Some(now), Some(next.min(end)));
    Ok(true)
}

async fn alert(ex: &(impl Executor + ?Sized), out: &mut Outbox, r: &Tower, h: TowerHit,
    settings: &mut Settings, now: i64, entered: bool) -> Result<(), CallError> {
    let destroyed = settings.hp[2] == 0.0;
    if !entered && !destroyed && settings.alert_ms.is_some_and(|last| now - last < ALERT_INTERVAL) {
        return Ok(());
    }
    let [shield, armor, hull] = settings.hp.map(|v| (!destroyed).then_some(v));
    let data = serde_json::json!({
        "solarSystemID": r.system_id, "moonID": r.moon_id, "typeID": r.type_id,
        "shieldValue": shield, "armorValue": armor, "hullValue": hull,
        "aggressorID": (h.aggressor > 0).then_some(h.aggressor),
        "aggressorCorpID": (h.corp > 0).then_some(h.corp), "aggressorAllianceID": h.alliance
    }).to_string();
    for pilot in audience(ex, r.corp_id).await? {
        infinity_service::notifications::post(ex, out, pilot, 75, 7, r.corp_id, &data).await?;
    }
    settings.alert_ms = Some(now);
    Ok(())
}

pub(crate) struct Projection {
    pub view: Option<Snapshot>,
    pub children: Vec<store::facilities::Facility>,
    pub debris: Option<i64>,
}

fn sample(h: TowerHit) -> Result<[f64; 3], CallError> {
    let mut after = h.after;
    require(after[2].is_finite())?;
    after[2] = after[2].max(0.0);
    require(h.before.iter().chain(&after).all(|v| (0.0..=1.0).contains(v)))?;
    Ok(after)
}

/// Publish parent and children in one actor turn, only after commit.
pub(crate) async fn hit(world: &World, h: TowerHit) -> anyhow::Result<Projection> {
    let sde = world.sde().clone();
    let seed = if h.after[2] <= 0.0 { crate::handshake::random_u64() } else { 0 };
    let projection = world.db().transaction(|tx, out: &mut Outbox| {
        let sde = sde.clone();
        Box::pin(async move { hit_in(tx, out, &sde, h, seed, now_ms()).await })
    }, |result, out| async move { dispatch_world(result, out, world) }).await
        .map_err(|e: CallError| anyhow::anyhow!("tower hit {}: {e:?}", h.item_id))?;
    scheduler::wake();
    Ok(projection)
}

pub(super) async fn hit_in(tx: &(impl Executor + ?Sized), out: &mut Outbox, sde: &Sde,
    h: TowerHit, seed: u64, now: i64) -> Result<Projection, CallError> {
    let Some(mut r) = store::get(tx, h.item_id, true).await? else {
        return Ok(Projection { view: None, children: vec![], debris: None });
    };
    require(r.version == h.version)?;
    let after = sample(h)?;
    let mut settings = Settings::load(&r)?;
    let old = jobs::Deadline::of(&r);
    let settled = fuel::settle(tx, out, sde, &mut r, &mut settings, now).await?;
    let damage = h.before.iter().zip(after).any(|(&a,b)| a > b);
    if r.phase == "reinforced" || (h.aggressor != 0 && !damage && after[2] > 0.0) {
        if !settled {
            return Ok(Projection { view: Some(snapshot(&r)?), children: vec![], debris: None });
        }
    } else {
        let entered = damage && r.phase == "online" && h.before[0] > 0.25 && after[0] <= 0.25
            && enter(tx, out, sde, &mut r, &mut settings, now).await?;
        settings.hp = if entered { [0.25, h.before[1], h.before[2]] } else { after };
        if settings.hp[2] == 0.0 || entered || (damage && h.aggressor != 0) {
            alert(tx, out, &r, h, &mut settings, now, entered).await?;
        }
    }
    let destroyed = settings.hp[2] == 0.0;
    if let Some(d) = old.filter(|d| destroyed || Some(d) != jobs::Deadline::of(&r).as_ref()) {
        scheduler::cancel(tx, &d.id()).await?;
    }
    if destroyed {
        let children = facilities::cascade(tx, r.item_id, true).await?;
        let debris = loss::destroy(tx, out, sde, &r, h, seed, filetime_from_unix_ms(now)).await?;
        return Ok(Projection { view: None, children, debris });
    }
    let Change(view, children) = save(tx, &mut r, &mut settings).await?;
    Ok(Projection { view: Some(view), children, debris: None })
}

#[cfg(all(test, feature = "tests-services"))]
#[test]
fn overkill_requires_a_finite_sample() {
    let mut hit = TowerHit { item_id: 1, version: 1, before: [1.0; 3], after: [0.0; 3],
        aggressor: 0, corp: 0, alliance: None, ship: None, weapon: None };
    hit.after[2] = -100.0;
    assert_eq!(sample(hit).unwrap(), [0.0; 3]);
    for bad in [f64::NAN, f64::NEG_INFINITY, f64::INFINITY, 1.1] {
        hit.after[2] = bad;
        assert!(sample(hit).is_err());
    }
}
