//! Persistent militia site authority and atomic capture/defense settlement.
//! Mirrors fwWarzoneSvc completion and inSpaceBracket capture terminals. Uses
//! game.fw_complexes, fw_systems, fw_statistics and the shared taxed LP ledger.
//! The system actor alone measures time, range and NPC deaths; no offline progress
//! or World calls occur inside these transactions. Callers hold the economy lock
//! through their transaction/outbox dispatch and resolve the site's retained content.
use std::collections::BTreeMap;
use crate::{db::outbox::{Outbox, SourceKey}, lua::{content::fw_complexes::Definitions, events::GameEvent}, space::World};
use infinity_core::{isk::IskAmount, messages::faction_warfare as text, time::{filetime_day_start, filetime_ticks_from_seconds, ms_from_filetime_ticks}};
use infinity_economy::bounty::reward_tax::{settle_reward, LoyaltyReward};
use infinity_sde::Sde;
use infinity_service::{call::{db_err, notify_error, CallError}, facts::{FactContext, FactOrigin, LoyaltyReason}};
use infinity_social::standings::LoyaltyMutation;
use infinity_storage::{Executor, dao::{facwar::{complexes as dao, systems, statistics}, wallets::journal::Entry}};
use super::{occupation, operations};

mod lifecycle;
pub(crate) use lifecycle::{ensure_in, flip_in, HubCapture};

#[derive(Clone, Debug)]
pub(crate) struct Participant { pub character_id: i64, pub context: FactContext }
#[derive(Clone, Debug)]
pub(crate) struct Completion {
    pub site_id: i64, pub winner_faction: i64, pub progress_ms: i64,
    pub participants: Vec<Participant>, pub occurred_at: i64,
}
pub(crate) struct CompletionEffects {
    pub site: dao::Site, pub update: operations::Update, pub participants: Vec<i64>,
    pub winner_faction: i64, pub conquered: bool, pub respawn_at: i64,
}
/// LP-only settlement never writes an ISK entry. These are client journal types
/// refAgentMissionReward/refCorporationTaxAgentRewards required by the shared API.
const REWARD_ENTRY: i32 = 33;
const TAX_ENTRY: i32 = 93;

/// Acquire the shared occupation serializer BEFORE any target-system/site lock.
async fn lock_system(ex: &(impl Executor + ?Sized), sde: &Sde, system: i64) -> Result<systems::System, CallError> {
    let first = sde.facwar.warzones().flat_map(|zone| zone.systems.iter()).min().copied()
        .ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
    systems::lock(ex, first).await.map_err(db_err)?.ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
    systems::lock(ex, system).await.map_err(db_err)?.ok_or_else(|| notify_error(text::INVALID_REQUEST))
}
async fn adjacency(ex: &(impl Executor + ?Sized), sde: &Sde, system: i64) -> Result<crate::lua::content::fw_complexes::Adjacency, CallError> {
    use crate::lua::content::fw_complexes::Adjacency;
    let rows = occupation::snapshot(ex).await.map_err(db_err)?;
    Ok(match occupation::adjacency(sde, &occupation::frontlines(sde, &rows), system) { "FL" => Adjacency::FL, "SL" => Adjacency::SL, _ => Adjacency::BL })
}
/// Equal positive integer shares, with the maximum remainder awarded in character
/// ID order. Both LP and actual system VP use the exact same allocation rule.
fn share(pool: i64, count: usize, index: usize) -> i64 {
    let count = count as i64;
    pool / count + i64::from((index as i64) < pool % count)
}

/// Returns None for an already terminal/withdrawn identity, never reissuing rewards.
/// Participant membership/range/hull eligibility is frozen once by the actor; the
/// transaction verifies its frozen natural source and exact warzone faction.
pub(crate) async fn complete_in<E: Send>(
    ex: &(impl Executor + ?Sized), outbox: &mut Outbox<E>, sde: &Sde,
    definitions: &Definitions, input: &Completion,
) -> Result<Option<CompletionEffects>, CallError> {
    let Some(identity) = dao::get(ex, input.site_id).await.map_err(db_err)? else { return Ok(None); };
    let system = lock_system(ex, sde, identity.system_id).await?;
    let Some(mut site) = dao::lock(ex, input.site_id).await.map_err(db_err)? else { return Ok(None); };
    if site.terminal.is_some() || site.owner_id != system.occupier_id { return Ok(None); }
    if site.content_version != definitions.version { return Err(notify_error(text::INVALID_REQUEST)); }
    let definition = definitions.site(site.dungeon_id).ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
    let zone = sde.facwar.warzone(system.system_id).ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
    if !zone.factions.contains(&input.winner_faction) || !zone.factions.contains(&site.owner_id) {
        return Err(notify_error(text::INVALID_REQUEST));
    }
    let conquered = input.winner_faction != site.owner_id;
    let duration = ms_from_filetime_ticks(filetime_ticks_from_seconds(definition.duration_seconds));
    if input.progress_ms != if conquered { duration } else { -duration } {
        return Err(notify_error(text::INVALID_REQUEST));
    }
    let mut participants = BTreeMap::new();
    for participant in &input.participants {
        let context = participant.context;
        if context.origin != FactOrigin::Natural || context.faction_id != Some(input.winner_faction)
            || context.system_id != Some(site.system_id) || context.ship_id.is_none() {
            return Err(notify_error(text::INVALID_REQUEST));
        }
        participants.entry(participant.character_id).or_insert(participant);
    }
    if participants.is_empty() { return Err(notify_error(text::INVALID_REQUEST)); }
    let distribution = definitions.distribution(adjacency(ex, sde, site.system_id).await?);
    let pool = definitions.lp_pool(definition, distribution, !conquered, system.vp_score);
    let mut next = system.clone();
    next.vp_score = (system.vp_score + definitions.vp_delta(definition, distribution, !conquered)).clamp(0, definitions.vulnerability_vp);
    let actual_vp = (next.vp_score - system.vp_score).abs();
    let terminal = if conquered { dao::Terminal::Captured } else { dao::Terminal::Defended };
    if !dao::finish(ex, site.site_id, terminal, input.progress_ms, input.occurred_at).await.map_err(db_err)? { return Ok(None); }
    let update = operations::update_in(ex, sde, &system, next).await?;
    let issuer = sde.facwar.militia_corporation(input.winner_faction).ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
    let mut counters: BTreeMap<(i64, i64), i64> = BTreeMap::new();
    let count = participants.len();
    for (index, (&character, participant)) in participants.iter().enumerate() {
        let lp = share(pool, count, index);
        if lp > 0 {
            settle_reward(ex, outbox, character, IskAmount::ZERO, Some(LoyaltyReward {
                issuer, amount: lp, mutation: LoyaltyMutation { reason: LoyaltyReason::FactionWarfare, occurred_at: input.occurred_at, context: participant.context },
            }), &Entry { actor_id: character, entry_type_id: REWARD_ENTRY, owner_id1: issuer, owner_id2: character,
                reference_id: site.site_id, created_at: input.occurred_at, description: "Faction warfare complex reward",
                market_transaction_id: None, order_id: None, side: 1 }, TAX_ENTRY).await?;
        }
        let vp = share(actual_vp, count, index);
        *counters.entry((statistics::CHARACTER, character)).or_default() += vp;
        if let Some(corporation) = participant.context.corporation_id { *counters.entry((statistics::CORPORATION, corporation)).or_default() += vp; }
        if let Some(alliance) = participant.context.alliance_id { *counters.entry((statistics::ALLIANCE, alliance)).or_default() += vp; }
        let event = if conquered {
            GameEvent::FactionWarfareComplexCaptured { char_id: character, site_id: site.site_id, dungeon_type: site.dungeon_id,
                archetype: definition.archetype, system_id: site.system_id, previous_owner: site.owner_id,
                faction: input.winner_faction, occurred_at: input.occurred_at, context: participant.context }
        } else {
            GameEvent::FactionWarfareComplexDefended { char_id: character, site_id: site.site_id, dungeon_type: site.dungeon_id,
                archetype: definition.archetype, system_id: site.system_id, owner: site.owner_id,
                faction: input.winner_faction, occurred_at: input.occurred_at, context: participant.context }
        };
        outbox.event_from(SourceKey::canonical(event.kind(), format!("{}:{character}", site.site_id), 0), event);
    }
    for ((kind, owner), vp) in counters {
        if vp > 0 { statistics::add(ex, filetime_day_start(input.occurred_at), kind, owner, input.winner_faction, 0, vp).await.map_err(db_err)?; }
    }
    site.terminal = Some(terminal);
    site.terminal_at = Some(input.occurred_at);
    site.progress_ms = input.progress_ms;
    let respawn_at = input.occurred_at + filetime_ticks_from_seconds(site.respawn_seconds);
    Ok(Some(CompletionEffects { site, update, participants: participants.keys().copied().collect(), winner_faction: input.winner_faction,
        conquered, respawn_at }))
}

/// Fanfare and state publication belong to the committed winner set only.
pub(crate) fn publish(world: &World, effects: CompletionEffects) {
    operations::publish(world, world.sde(), effects.update);
    for character in effects.participants {
        world.notify_pilot(character, "OnFacWarDungeonCompleted", vec![marshal::Value::Bool(effects.conquered), marshal::Value::Int(effects.winner_faction)]);
    }
}

#[cfg(all(test, feature = "tests-services"))]
mod tests;
