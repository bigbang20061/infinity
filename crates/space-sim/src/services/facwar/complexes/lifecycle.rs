//! Lazy quota generation, delayed replacement and immediate infrastructure capture.
//! Mirrors factionwarfare occupation states using retained authored quota policy,
//! game.fw_complexes and fw_systems. Scene materialization is the caller's same-
//! transaction exploration bridge; this module never calls the space actor.
use super::*;
use infinity_core::time::filetime_ticks_from_seconds;

#[derive(Clone, Debug)]
pub(crate) struct HubCapture {
    pub system_id: i64, pub expected_owner: i64, pub attacker_faction: i64,
    pub remaining_hull_fraction: f64, pub occurred_at: i64,
}
pub(crate) struct FlipEffects {
    pub update: operations::Update, pub withdrawn: Vec<i64>, pub sites: Vec<dao::Site>,
}
/// Server policy: a real vulnerable infrastructure hub flips at one percent hull.
const CAPTURE_HULL_FRACTION: f64 = 0.01;

/// Serialize generation against settlement and flips; never run from a tick.
/// Active old-version sites retain their terms, whereas newly generated sites bind
/// the supplied retained content version. Terminal history prevents reuse/rewards.
pub(crate) async fn ensure_in(ex: &(impl Executor + ?Sized), sde: &Sde, definitions: &Definitions, system_id: i64, now: i64) -> Result<Vec<dao::Site>, CallError> {
    let system = lock_system(ex, sde, system_id).await?;
    ensure_locked(ex, sde, definitions, &system, now).await
}
async fn ensure_locked(ex: &(impl Executor + ?Sized), sde: &Sde, definitions: &Definitions, system: &systems::System, now: i64) -> Result<Vec<dao::Site>, CallError> {
    let distribution = definitions.distribution(adjacency(ex, sde, system.system_id).await?);
    let mut latest = BTreeMap::<i64, dao::Site>::new();
    for site in dao::load(ex, system.system_id).await.map_err(db_err)? {
        if latest.get(&site.slot).is_none_or(|old| site.generation > old.generation) { latest.insert(site.slot, site); }
    }
    // Slot is the tier's index in the ordered quota, stable for all three states.
    let quota = distribution.tiers.len() as i64;
    for site in latest.values_mut() {
        if site.terminal.is_none() && (site.owner_id != system.occupier_id || site.slot >= quota
            || (site.touched_at.is_none() && now >= site.expires_at)) {
            dao::finish(ex, site.site_id, dao::Terminal::Withdrawn, site.progress_ms, now).await.map_err(db_err)?;
            site.terminal = Some(dao::Terminal::Withdrawn);
            site.terminal_at = Some(now);
        }
    }
    let mut active = Vec::with_capacity(distribution.tiers.len());
    for (slot, &tier) in distribution.tiers.iter().enumerate() {
        let previous = latest.get(&(slot as i64));
        if let Some(site) = previous {
            if site.terminal.is_none() { active.push(site.clone()); continue; }
            if site.owner_id == system.occupier_id && site.terminal != Some(dao::Terminal::Withdrawn)
                && site.terminal_at.is_some_and(|at| now < at + filetime_ticks_from_seconds(site.respawn_seconds)) { continue; }
        }
        let generation = previous.map_or(0, |site| site.generation + 1);
        let definition = definitions.select_site(system.occupier_id, tier, generation as u64)
            .ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
        let site = dao::Site { site_id: infinity_storage::dao::exploration::next_site_id(ex).await.map_err(db_err)?,
            system_id: system.system_id, dungeon_id: definition.dungeon_id, content_version: definitions.version.clone(),
            owner_id: system.occupier_id, slot: slot as i64, generation, progress_ms: 0,
            npc_remaining: definition.npc_groups.len() as i64, npc_dead_slots: Vec::new(), npc_respawn_at: None,
            created_at: now, expires_at: now + filetime_ticks_from_seconds(definitions.untouched_expiry_seconds),
            respawn_seconds: definitions.respawn_seconds, touched_at: None, terminal: None, terminal_at: None };
        dao::insert(ex, &site).await.map_err(db_err)?;
        active.push(site);
    }
    Ok(active)
}

/// The hit has already been accepted by the actor against the real hub. Reject
/// stale ownership, non-warzone attackers and non-vulnerable systems atomically.
/// The caller rebuilds/repairs the SAME persistent hub and materializes returned
/// exploration identities before COMMIT, then applies returned actor effects.
pub(crate) async fn flip_in(ex: &(impl Executor + ?Sized), sde: &Sde, definitions: &Definitions, input: &HubCapture) -> Result<Option<FlipEffects>, CallError> {
    if !input.remaining_hull_fraction.is_finite() || input.remaining_hull_fraction < 0.0
        || input.remaining_hull_fraction > CAPTURE_HULL_FRACTION { return Ok(None); }
    let system = lock_system(ex, sde, input.system_id).await?;
    let zone = sde.facwar.warzone(input.system_id).ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
    if system.occupier_id != input.expected_owner || system.vp_score < definitions.vulnerability_vp
        || !zone.factions.contains(&system.occupier_id) || !zone.factions.contains(&input.attacker_faction)
        || input.attacker_faction == system.occupier_id { return Ok(None); }
    let mut next = system.clone();
    next.occupier_id = input.attacker_faction;
    next.vp_score = 0;
    next.date_taken = Some(input.occurred_at);
    dao::repair_hub(ex, system.system_id).await.map_err(db_err)?;
    let update = operations::update_in(ex, sde, &system, next.clone()).await?;
    let mut withdrawn = Vec::new();
    for site in dao::load(ex, system.system_id).await.map_err(db_err)? {
        if site.terminal.is_none() && dao::finish(ex, site.site_id, dao::Terminal::Withdrawn, site.progress_ms, input.occurred_at).await.map_err(db_err)? { withdrawn.push(site.site_id); }
    }
    let sites = ensure_locked(ex, sde, definitions, &next, input.occurred_at).await?;
    Ok(Some(FlipEffects { update, withdrawn, sites }))
}
