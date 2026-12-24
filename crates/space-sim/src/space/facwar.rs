//! Actor-owned faction-warfare capture and hub admission.
//! Mirrors the captureData consumer in inSpaceBracket.py. Durable identities,
//! signed progress and committed NPC losses use the exploration checkpoint;
//! rewards and occupation remain with services::facwar::complexes. Offline
//! systems never advance capture time and online participants are not retained.
use std::{collections::BTreeMap, sync::Arc};
use infinity_core::{consts::GROUP_CAPSULE, time::{filetime_now, filetime_ticks_from_seconds, MILLISECONDS_PER_SECOND}};
use infinity_service::facts::FactContext;
use infinity_storage::dao::facwar::complexes::{Checkpoint, Site};
use crate::{lua::content::fw_complexes::{Definitions, Tier}, services::facwar::complexes::{Completion, Participant}, space::{System, dist, MODE_WARP}};

mod hub;
#[cfg(all(test, feature = "tests-space"))]
mod tests;

#[derive(Default)]
pub(crate) struct State {
    pub(crate) sites: BTreeMap<i64, Scene>,
    pub(crate) hub: Option<hub::Hub>,
    pub(crate) refresh_at: Option<i64>,
    pub(crate) refreshing: bool,
}

pub(crate) struct Scene {
    pub(crate) row: Site,
    pub(crate) policy: Arc<Definitions>,
    pub(crate) center: [f64; 3],
    pub(crate) radius: f64,
    pub(crate) gate: Option<i64>,
    pub(crate) npcs: Vec<(i64, i64)>,
    pub(crate) db: crate::db::Db,
    pub(crate) world: std::sync::Weak<crate::space::World>,
    pub(crate) last_tick: i64,
    pub(crate) finishing: bool,
    pub(crate) spawning: bool,
    pub(crate) revision: u64,
    pub(crate) saved_revision: u64,
    pub(crate) templates: Vec<(i64, Arc<crate::services::combat::npc::SpawnTemplate>)>,
    pub(crate) direction: i8,
    pub(crate) display_faction: i64,
}

#[derive(Clone)]
pub(crate) enum Capture {
    Site { checkpoint: Checkpoint, revision: u64 },
    Hub { item: i64, generation: i64, health: [f64; 3], membership: u64, revision: u64 },
}

/// Completion takes a second actor-time sample, never an archived roster.
fn participant(actor: &System, ball: &crate::space::Ball, center: [f64; 3], radius: f64) -> Option<Participant> {
    if ball.cloak != 0 || ball.mode == MODE_WARP || actor.combat_phase(ball.id) != Some(crate::space::combat::CombatPhase::Live) { return None; }
    let sde = actor.sde()?;
    if sde.types.get(ball.type_id)?.group_id == Some(GROUP_CAPSULE) { return None; }
    if dist(actor.sample_position(ball.id)?, center) > radius { return None; }
    let character_id = ball.char_id?;
    let faction_id = actor.current_law_inputs(ball.id)?.war_faction_id?;
    Some(Participant { character_id, context: FactContext {
        corporation_id: (ball.corp_id > 0).then_some(ball.corp_id),
        alliance_id: (ball.alliance_id > 0).then_some(ball.alliance_id), faction_id: Some(faction_id),
        ship_id: Some(ball.id), ship_type_id: Some(ball.type_id), system_id: Some(actor.system_id()),
        station_id: None, origin: actor.combat_fact_origin(ball.id),
    } })
}

/// One signed clock; population never scales its speed.
fn advance(progress: i64, duration: i64, elapsed: i64, attackers: bool, defenders: bool, cleared: bool) -> i64 {
    if attackers == defenders { progress }
    else if defenders { (progress - elapsed).max(-duration) }
    else if cleared { (progress + elapsed).min(duration) }
    else { progress }
}

impl System {
    pub(crate) fn facwar_install(&mut self, mut scene: Scene) {
        scene.last_tick = self.current_time();
        self.facwar_state.sites.insert(scene.row.site_id, scene);
    }
    pub(crate) fn facwar_has_site(&self, site: i64) -> bool { self.facwar_state.sites.contains_key(&site) }
    pub(crate) fn facwar_remove(&mut self, site: i64) {
        if let Some(scene) = self.facwar_state.sites.remove(&site) {
            for (npc, _) in scene.npcs { self.remove_ball(npc); }
            if let Some(gate) = scene.gate { self.remove_ball(gate); }
            self.remove_ball(site);
            self.remove_dungeon_regions(site);
        }
    }
    pub(crate) fn facwar_checkpoint(&self) -> Vec<Capture> {
        let mut captures: Vec<_> = self.facwar_state.sites.values().filter(|s| s.revision != s.saved_revision).map(|s| Capture::Site {
            revision: s.revision, checkpoint: Checkpoint { site_id: s.row.site_id, progress_ms: s.row.progress_ms,
                npc_remaining: s.row.npc_remaining, npc_dead_slots: s.row.npc_dead_slots.clone(),
                npc_respawn_at: s.row.npc_respawn_at, touched_at: s.row.touched_at },
        }).collect();
        if let Some(hub) = self.facwar_state.hub.as_ref() {
            if let Some(health) = self.facwar_hub_health(hub.id) {
                if let Some(record) = self.actor_combat.get(&hub.id).filter(|record| health != hub.saved_health || record.revision != record.saved_revision) {
                    captures.push(Capture::Hub { item: hub.id, generation: hub.generation, health,
                        membership: record.membership_generation, revision: record.revision });
                }
            }
        }
        captures
    }
    pub(crate) fn facwar_acknowledge(&mut self, saved: &[Capture]) {
        for capture in saved { match capture {
            Capture::Site { checkpoint, revision } => if let Some(scene) = self.facwar_state.sites.get_mut(&checkpoint.site_id) {
                scene.saved_revision = scene.saved_revision.max(*revision);
            },
            Capture::Hub { item, generation, health, membership, revision } => {
                if let Some(hub) = self.facwar_state.hub.as_mut().filter(|hub| hub.id == *item && hub.generation == *generation) {
                    hub.saved_health = *health;
                    self.acknowledge_condition(*item, *membership, *revision);
                }
            },
        } }
    }
    fn facwar_hub_health(&self, item: i64) -> Option<[f64; 3]> {
        let (max, readout) = self.combat_health_scalars(item)?;
        Some(std::array::from_fn(|axis| if max[axis] <= 0.0 { 1.0 } else if axis == 0 {
            (readout[axis] / max[axis]).clamp(0.0, 1.0)
        } else { (1.0 - readout[axis] / max[axis]).clamp(0.0, 1.0) }))
    }
    pub(crate) fn facwar_dirty(&self) -> bool {
        self.facwar_state.sites.values().any(|s| s.revision != s.saved_revision)
            || self.facwar_state.hub.as_ref().is_some_and(|hub| self.facwar_hub_health(hub.id).is_some_and(|health|
                health != hub.saved_health || self.actor_combat.get(&hub.id).is_some_and(|record| record.revision != record.saved_revision)))
    }
    /// Called only after the real NPC loss transaction commits.
    pub(crate) fn facwar_npc_killed(&mut self, npc: i64) {
        for scene in self.facwar_state.sites.values_mut() {
            if let Some((_, slot)) = scene.npcs.iter().find(|(id, _)| *id == npc) {
                if !scene.row.npc_dead_slots.contains(slot) {
                    scene.row.npc_dead_slots.push(*slot);
                    scene.row.npc_dead_slots.sort_unstable();
                    scene.row.npc_remaining -= 1;
                    scene.revision += 1;
                }
                break;
            }
        }
    }
    /// Group callback proves committed deaths, not disappearance or unload.
    pub(crate) fn facwar_group_cleared(&mut self, site: i64) {
        let Some(scene) = self.facwar_state.sites.get_mut(&site) else { return };
        if scene.npcs.iter().any(|(_, slot)| !scene.row.npc_dead_slots.contains(slot)) { return; }
        scene.npcs.clear();
        if scene.policy.site(scene.row.dungeon_id).is_some_and(|d| d.tier == Tier::Scout) && !scene.finishing {
            scene.row.npc_respawn_at = Some(filetime_now() + filetime_ticks_from_seconds(scene.policy.scout_npc_respawn_seconds));
            scene.revision += 1;
        }
    }
    /// Run once per existing actor destiny evolution, with no database work.
    pub(crate) fn facwar_tick(&mut self) {
        if !self.facwar_state.refreshing && self.facwar_state.refresh_at.is_some_and(|due| due <= filetime_now()) {
            self.facwar_state.refreshing = true;
            if let Some(hub) = self.facwar_state.hub.as_ref() {
                let (db, weak, system) = (hub.db.clone(), hub.world.clone(), self.system_id());
                self.defer(async move { if let Some(world) = weak.upgrade() {
                    if let Err(error) = crate::services::exploration::facwar::refresh(&db, &world, system, false).await {
                        tracing::warn!(system, ?error, "FW scene refresh failed");
                        world.post(system, |s| s.facwar_state.refreshing = false);
                    }
                } });
            }
        }
        let mut scenes = std::mem::take(&mut self.facwar_state.sites);
        for (&id, scene) in &mut scenes {
            if !scene.finishing {
                let elapsed = (self.current_time() - scene.last_tick).max(0) * MILLISECONDS_PER_SECOND;
                scene.last_tick = self.current_time();
                let zone = self.sde().and_then(|sde| sde.facwar.warzone(self.system_id()));
                let attacker = zone.and_then(|z| z.factions.into_iter().find(|f| *f != scene.row.owner_id));
                let mut attackers = false;
                let mut defenders = false;
                for ball in self.pilots() {
                    let Some(p) = participant(self, ball, scene.center, scene.radius) else { continue };
                    defenders |= p.context.faction_id == Some(scene.row.owner_id);
                    attackers |= p.context.faction_id == attacker;
                }
                if attackers || defenders {
                    if scene.row.touched_at.is_none() { scene.row.touched_at = Some(filetime_now()); scene.revision += 1; }
                }
                let definition = scene.policy.site(scene.row.dungeon_id).expect("compiled FW site");
                let duration = definition.duration_seconds * MILLISECONDS_PER_SECOND;
                let next = advance(scene.row.progress_ms, duration, elapsed, attackers, defenders, scene.row.npc_remaining == 0);
                if next != scene.row.progress_ms { scene.row.progress_ms = next; scene.revision += 1; }
                let direction = if attackers == defenders { 0 } else if defenders { -1 } else if scene.row.npc_remaining == 0 { 1 } else { 0 };
                if direction != scene.direction {
                    scene.direction = direction;
                    if direction < 0 { scene.display_faction = scene.row.owner_id; }
                    else if let Some(attacker) = attacker.filter(|_| direction > 0) { scene.display_faction = attacker; }
                    self.publish_slim_field(id, "capturePoint", Some(capture_data(scene, self.now_ms())));
                }
                if next.abs() == duration {
                    let winner = if next > 0 { attacker } else { Some(scene.row.owner_id) };
                    if let Some(winner) = winner {
                        let mut participants: Vec<_> = self.pilots().filter_map(|b| participant(self, b, scene.center, scene.radius))
                            .filter(|p| p.context.faction_id == Some(winner)).collect();
                        participants.sort_unstable_by_key(|p| p.character_id);
                        participants.dedup_by_key(|p| p.character_id);
                        if !participants.is_empty() {
                            scene.finishing = true;
                            let input = Completion { site_id: id, winner_faction: winner, progress_ms: next, participants, occurred_at: filetime_now() };
                            let (db, weak, policy) = (scene.db.clone(), scene.world.clone(), scene.policy.clone());
                            let system = self.system_id();
                            self.defer(async move {
                                if let Some(world) = weak.upgrade() {
                                    if let Err(error) = crate::services::exploration::facwar::complete(&db, &world, policy, input).await {
                                        tracing::warn!(site = id, ?error, "FW completion failed");
                                        world.post(system, move |s| { if let Some(scene) = s.facwar_state.sites.get_mut(&id) { scene.finishing = false; } });
                                    }
                                }
                            });
                        }
                    }
                }
                if !scene.finishing && !scene.spawning && scene.row.npc_respawn_at.is_some_and(|at| at <= filetime_now()) {
                    scene.spawning = true;
                    let (db, weak, system) = (scene.db.clone(), scene.world.clone(), self.system_id());
                    self.defer(async move { if let Some(world) = weak.upgrade() {
                        if let Err(error) = crate::services::exploration::facwar::respawn_npcs(&db, &world, system, id).await {
                            tracing::warn!(site = id, ?error, "FW NPC respawn failed");
                            world.post(system, move |s| { if let Some(scene) = s.facwar_state.sites.get_mut(&id) { scene.spawning = false; } });
                        }
                    } });
                }
            }
        }
        self.facwar_state.sites = scenes;
    }
    pub(crate) fn facwar_unload_blocked(&self) -> Option<&'static str> {
        (self.facwar_state.refreshing || self.facwar_state.hub.as_ref().is_some_and(|hub| hub.pending)
            || self.facwar_state.sites.values().any(|scene| scene.finishing || scene.spawning)).then_some("fw_pending_terminal")
    }
    pub(crate) fn facwar_restorable_ball(&self, item: i64) -> bool {
        self.facwar_state.hub.as_ref().is_some_and(|hub| hub.id == item)
            || self.facwar_state.sites.values().any(|scene| scene.row.site_id == item || scene.gate == Some(item))
    }
    pub(crate) fn facwar_restorable_combat(&self, item: i64) -> bool {
        self.facwar_state.hub.as_ref().is_some_and(|hub| hub.id == item && !hub.pending)
    }
    pub(crate) fn facwar_npc_target_allowed(&self, npc: i64, target: i64) -> Option<bool> {
        let scene = self.facwar_state.sites.values().find(|scene| scene.npcs.iter().any(|(id, _)| *id == npc))?;
        let faction = self.current_law_inputs(target).and_then(|inputs| inputs.war_faction_id);
        let attacker = self.sde()?.facwar.warzone(self.system_id())?.factions.into_iter().find(|id| *id != scene.row.owner_id);
        Some(faction.is_some() && faction == attacker)
    }
}

pub(crate) async fn persist(ex: &(impl infinity_storage::Executor + ?Sized), captures: &[Capture]) -> Result<(), infinity_storage::Error> {
    for capture in captures { match capture {
        Capture::Site { checkpoint, .. } => { infinity_storage::dao::facwar::complexes::checkpoint(ex, checkpoint).await?; }
        Capture::Hub { item, generation, health, .. } => { infinity_storage::dao::facwar::complexes::checkpoint_hub(ex, *item, *generation, *health).await?; }
    } }
    Ok(())
}

pub(crate) fn capture_data(scene: &Scene, now_ms: i64) -> marshal::Value {
    use marshal::Value;
    let definition = scene.policy.site(scene.row.dungeon_id).expect("compiled FW site");
    let duration = definition.duration_seconds * MILLISECONDS_PER_SECOND;
    let progress = if scene.display_faction == scene.row.owner_id { -scene.row.progress_ms } else { scene.row.progress_ms };
    Value::Dict(vec![
        (Value::str("points"), Value::Float(progress as f64 / duration as f64 * 100.0)),
        (Value::str("captureTime"), Value::Float(definition.duration_seconds as f64 / infinity_core::consts::SECONDS_PER_MINUTE as f64)),
        (Value::str("captureID"), if scene.direction == 0 { Value::str("contested") } else { Value::Int(scene.display_faction) }),
        (Value::str("lastCapturing"), Value::Int(scene.display_faction)),
        (Value::str("lastIncident"), Value::Int(infinity_core::time::filetime_from_unix_ms(now_ms))),
    ])
}
