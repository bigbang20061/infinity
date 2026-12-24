//! Physical FW scenes and prepared NPC births. Two rooms are separated by the
//! authored native-grid distance; no second visibility scope is introduced.
//! Surviving group identities may use existing NPC sleep; committed dead slots
//! and Scout respawn state survive restart through the same actor checkpoint.
use super::*;
use crate::space::{facwar::Scene, system::warp_arrival::ArrivalCallback};

/// Each slot has its own out-of-ecliptic lane beyond every celestial surface.
/// Both rooms share the lane, so their X separation cannot approach a celestial.
pub(super) fn position(sde: &Sde, system: i64, slot: i64, definitions: &Definitions) -> V3 {
    let clearance = definitions.layout.celestial_clearance_m as f64;
    let top = sde.map.celestials(system).map(|c| c.y.unwrap_or(0.0) + sde.celestial_radius(c) as f64)
        .chain(sde.map.stations().filter(|s| s.solar_system_id == Some(system)).map(|s| s.y.unwrap_or(0.0)))
        .fold(0.0_f64, f64::max);
    [0.0, top + clearance * (2.0 + 2.0 * slot as f64), 0.0]
}
fn center(site: &Site, definitions: &Definitions) -> V3 {
    let open = definitions.site(site.dungeon_id.expect("FW dungeon identity")).is_some_and(|d| d.variant == Variant::Open);
    [site.pos[0] + if open { 0.0 } else { definitions.layout.inner_offset_m as f64 }, site.pos[1], site.pos[2]]
}

pub(super) async fn publish(db: &Db, world: &Arc<World>, system: i64, rows: Vec<rows::Site>, sites: Vec<Site>,
    hub: rows::Hub, occupation: infinity_storage::dao::facwar::systems::System, definitions: Arc<Definitions>, rebuild_hub: bool) -> Result<(), CallError> {
    let active: HashSet<_> = rows.iter().filter(|r| r.terminal.is_none()).map(|r| r.site_id).collect();
    let old: Vec<_> = state().sites.values().filter(|site| site.system == system && owns(site) && !active.contains(&site.id)).cloned().collect();
    for site in &old { state().sites.remove(&site.id); }
    let removed: Vec<_> = old.iter().map(|site| site.id).collect();
    world.with(system, move |s| { for site in removed { s.facwar_remove(site); } }).await;
    let mut added = Vec::new();
    for site in &sites {
        if !state().sites.contains_key(&site.id) { added.push(site.clone()); }
        let mut st = state();
        if let Some(previous) = st.sites.get_mut(&site.id) {
            let npcs = previous.npcs.take();
            *previous = site.clone();
            previous.npcs = npcs;
        } else { st.sites.insert(site.id, site.clone()); }
    }
    for row in rows.into_iter().filter(|row| row.terminal.is_none()) {
        let site_id = row.site_id;
        if world.with(system, move |s| s.facwar_has_site(site_id)).await == Some(true) { continue; }
        let site = sites.iter().find(|site| site.id == row.site_id).ok_or_else(|| invalid("scanner identity missing"))?;
        let policy = policy(Some(&row.content_version))?;
        let definition = policy.site(row.dungeon_id).ok_or_else(|| invalid("retained dungeon missing"))?;
        let faction = policy.faction(row.owner_id).ok_or_else(|| invalid("capture faction missing"))?;
        let corporation = world.sde().facwar.militia_corporation(row.owner_id).ok_or_else(|| invalid("NPC corporation missing"))?;
        let mut templates = Vec::new();
        let _law = crate::services::crimewatch::law::LawCold::acquire(world).await;
        for (index, group) in definition.npc_groups.iter().enumerate() {
            let group = faction.npc_groups.iter().find(|entry| entry.group_id == *group).ok_or_else(|| invalid("NPC group missing"))?;
            let ty = group.type_ids[(row.generation as usize + index) % group.type_ids.len()];
            templates.push((index as i64, Arc::new(crate::services::combat::npc::SpawnTemplate::prepare(world, ty, corporation).await?)));
        }
        drop(_law);
        let capture_type = faction.capture_type;
        let point = center(site, &policy);
        let radius = world.sde().types.attribute(capture_type, policy.layout.capture_range_attribute).ok_or_else(|| invalid("capture radius missing"))?;
        let capture_radius = world.sde().types.get(capture_type).and_then(|ty| ty.radius).ok_or_else(|| invalid("capture type radius missing"))? as f32;
        let gate = (definition.variant != Variant::Open).then(|| crate::services::missions::NEXT_NPC_ID.fetch_add(1, Ordering::Relaxed));
        let gate_ball = if let Some(id) = gate {
            let radius = world.sde().types.get(policy.layout.gate_type).and_then(|ty| ty.radius)
                .ok_or_else(|| invalid("gate radius missing"))?;
            Some(site_ball(id, policy.layout.gate_type, site.pos, radius as f32, None))
        } else { None };
        let mut beacon = site_ball(row.site_id, capture_type, point, capture_radius, None);
        beacon.owner_id = row.owner_id;
        let next_expiry = row.touched_at.is_none().then_some(row.expires_at);
        let display_faction = if row.progress_ms > 0 {
            world.sde().facwar.warzone(system).and_then(|zone| zone.factions.into_iter().find(|faction| *faction != row.owner_id)).ok_or_else(|| invalid("capture attacker missing"))?
        } else { row.owner_id };
        let scene = Scene { display_faction, row, policy, center: point, radius, gate,
            npcs: Vec::new(), db: db.clone(), world: Arc::downgrade(world), last_tick: 0, finishing: false,
            spawning: false, revision: 0, saved_revision: 0, templates, direction: 0 };
        let prior_npcs = state().sites.get(&site_id).and_then(|site| site.npcs.clone()).unwrap_or_default();
        beacon.slim.push(("capturePoint", crate::space::facwar::capture_data(&scene, infinity_core::time::now_ms())));
        let spawn = world.with(system, move |s| {
            let mut scene = scene;
            let slots: Vec<_> = scene.templates.iter().map(|(slot, _)| *slot).filter(|slot| !scene.row.npc_dead_slots.contains(slot)).collect();
            scene.npcs = prior_npcs.into_iter().filter(|id| s.ball(*id).is_some()).zip(slots).collect();
            let spawn = scene.row.touched_at.is_some() && scene.row.npc_remaining > 0 && scene.npcs.is_empty();
            scene.spawning = spawn;
            if scene.gate.is_some() {
                let reach = scene.radius + scene.policy.layout.landing_distance_m as f64;
                s.install_dungeon_regions(site_id, vec![[scene.center.map(|v| v - reach), scene.center.map(|v| v + reach)]]);
            }
            if let Some(gate) = gate_ball { s.add_dungeon_object(site_id, gate); }
            s.add_dungeon_object(site_id, beacon);
            s.facwar_install(scene);
            if let Some(due) = next_expiry { s.facwar_state.refresh_at = Some(s.facwar_state.refresh_at.map_or(due, |old| old.min(due))); }
            spawn
        }).await.ok_or_else(|| invalid("scene actor disappeared"))?;
        if spawn { respawn_npcs(db, world, system, site_id).await?; }
    }
    let attacker = world.sde().facwar.warzone(system).and_then(|z| z.factions.into_iter().find(|f| *f != occupation.occupier_id)).ok_or_else(|| invalid("hub attacker missing"))?;
    let owner = occupation.occupier_id;
    let vp = occupation.vp_score;
    let (db, weak) = (db.clone(), Arc::downgrade(world));
    let sde = world.sde().clone();
    let hub_position = position(&sde, system, definitions.distribution.iter().map(|d| d.tiers.len()).max().unwrap_or(0) as i64 + 1, &definitions);
    let faction = definitions.faction(owner).ok_or_else(|| invalid("hub faction missing"))?;
    let hub_type = faction.ihub_type;
    let hub_radius = sde.types.get(hub_type).and_then(|ty| ty.radius).ok_or_else(|| invalid("hub type radius missing"))? as f32;
    let hub_id = hub.item_id;
    let mut hub_ball = site_ball(hub_id, hub_type, hub_position, hub_radius, None);
    let corporation = sde.facwar.militia_corporation(owner).ok_or_else(|| invalid("hub corporation missing"))?;
    hub_ball.owner_id = corporation;
    hub_ball.corp_id = corporation;
    hub_ball.slim.push(("factionID", Value::Int(owner)));
    hub_ball.health = hub.health;
    let _law = crate::services::crimewatch::law::LawCold::acquire(world).await;
    let needs_hub = rebuild_hub || world.with(system, move |s| s.ball(hub_id).is_none()).await.unwrap_or(true);
    let hub_law = if needs_hub { Some(crate::services::crimewatch::law::cold_inputs(world, &sde, corporation, hub_type).await?) } else { None };
    world.with(system, move |s| {
        if rebuild_hub || s.ball(hub_id).is_none() {
            if s.ball(hub_id).is_some() { s.remove_ball(hub_id); }
            s.add_ship(hub_ball);
            let fit = crate::services::fit::Fit::for_space_type(sde, hub_type, Vec::new());
            let stats = crate::services::combat::groups_health::ShipStats::from_fit(&fit.dogma, infinity_dogma::Key::Ship);
            let now = std::array::from_fn(|axis| stats.max[axis] * hub.health[axis]);
            s.install_condition(hub_id, crate::services::combat::groups_health::Condition { stats, now, shield_at: filetime_now() }, fit);
            let membership = s.combat_membership_generation(hub_id).ok_or_else(|| invalid("hub combat membership missing"))?;
            if !s.bind_cold_law(hub_id, membership, hub_law.ok_or_else(|| invalid("hub legal admission missing"))?) {
                return Err(invalid("hub legal admission changed"));
            }
        }
        s.facwar_install_hub(hub, owner, attacker, vp, db, weak, definitions);
        s.facwar_state.refreshing = false;
        s.facwar_state.refresh_at = s.facwar_state.sites.values().filter(|scene| scene.row.touched_at.is_none()).map(|scene| scene.row.expires_at).min();
        Ok::<(), CallError>(())
    }).await.ok_or_else(|| invalid("hub actor disappeared"))??;
    scanning::broadcast_sites(world, system, &added, &old).await;
    Ok(())
}

pub(in crate::services::exploration) fn landing_position(site: &Site, inner: bool) -> Result<V3, CallError> {
    let definitions = policy(site.content_version.as_deref())?;
    let open = definitions.site(site.dungeon_id.ok_or_else(|| invalid("dungeon identity"))?).is_some_and(|d| d.variant == Variant::Open);
    if !inner && !open { return Ok(site.pos); }
    let mut point = center(site, &definitions);
    point[0] += definitions.layout.landing_distance_m as f64;
    Ok(point)
}

pub(in crate::services::exploration) fn arrival_callback(db: &Db, world: &Arc<World>, site: &Site, inner: bool) -> ArrivalCallback {
    let (db, weak, system, id) = (db.clone(), Arc::downgrade(world), site.system, site.id);
    Box::new(move |s| s.defer(async move { if let Some(world) = weak.upgrade() {
        if let Err(error) = arrive(&db, &world, system, id, inner).await { warn!(site = id, ?error, "FW arrival failed"); }
    } }))
}

pub(crate) async fn arrive(db: &Db, world: &Arc<World>, system: i64, site: i64, inner: bool) -> Result<(), CallError> {
    let activate = world.with(system, move |s| {
        let Some(scene) = s.facwar_state.sites.get_mut(&site) else { return false };
        if scene.row.touched_at.is_none() { scene.row.touched_at = Some(filetime_now()); scene.revision += 1; }
        if !inner && scene.gate.is_some() { return false; }
        if scene.spawning || !scene.npcs.is_empty() || scene.row.npc_remaining == 0 { return false; }
        scene.spawning = true;
        true
    }).await.unwrap_or(false);
    if activate { respawn_npcs(db, world, system, site).await?; }
    Ok(())
}

pub(crate) async fn respawn_npcs(_db: &Db, world: &Arc<World>, system: i64, site: i64) -> Result<(), CallError> {
    let weak = Arc::downgrade(world);
    world.with(system, move |s| {
        let Some(mut scene) = s.facwar_state.sites.remove(&site) else { return Ok(()) };
        if scene.finishing { scene.spawning = false; s.facwar_state.sites.insert(site, scene); return Ok(()); }
        if scene.row.npc_respawn_at.is_some_and(|due| due <= filetime_now()) {
            scene.row.npc_dead_slots.clear();
            scene.row.npc_remaining = scene.templates.len() as i64;
            scene.row.npc_respawn_at = None;
            scene.revision += 1;
        }
        let world = weak.upgrade().ok_or_else(|| invalid("NPC World gone"))?;
        let corporation = world.sde().facwar.militia_corporation(scene.row.owner_id).ok_or_else(|| invalid("NPC corporation missing"))?;
        let result = (|| {
            for (slot, template) in &scene.templates {
                if scene.row.npc_dead_slots.contains(slot) { continue; }
                let id = template.spawn(s, scene.db.clone(), weak.clone(), &world, corporation, scene.center)?;
                scene.npcs.push((id, *slot));
            }
            Ok(())
        })();
        if result.is_err() { for (id, _) in scene.npcs.drain(..) { s.remove_ball(id); } }
        scene.spawning = false;
        let ids: Vec<_> = scene.npcs.iter().map(|(id, _)| *id).collect();
        let db = scene.db.clone();
        s.facwar_state.sites.insert(site, scene);
        if result.is_ok() {
            super::super::dungeons::waves::attach_group(s, db, weak, site, String::new(), ids.clone());
            if let Some(site) = state().sites.get_mut(&site) { site.npcs = Some(ids); }
        }
        result
    }).await.ok_or_else(|| invalid("NPC actor disappeared"))?
}
