//! Canonical, historical source projection for ship adaptation missions.
//! Facts retain occurrence hull/time and actual accepted HP/GJ. Neither current
//! character fittings nor nominal module amounts are authority for old events.
//! Legacy envelopes without captured provenance are intentionally ineligible.

use infinity_core::{binary_amount::BinaryAmount, consts::{CATEGORY_SHIP, GROUP_CAPSULE}};
use infinity_service::{call::{db_err, CallError}, facts::{FactContext, FactOrigin, SiteKind}};
use infinity_sde::Sde;
use crate::{lua::events::{GameEvent, combat::CombatActionKind}, progress::EventEnvelope};
use super::matching::Family;

/// Existing map-derived exploration classes for high- and low-security space.
const HIGH_SECURITY_CLASS: i64 = 7;
const LOW_SECURITY_CLASS: i64 = 8;

pub(super) struct Fact {
    pub character: i64,
    pub hull: i32,
    pub family: Family,
    pub at: i64,
    pub ordinal: i64,
    pub amount: BinaryAmount,
    pub destination: Option<i64>,
    pub security_class: Option<i64>,
    pub target_player: Option<i64>,
    pub mission_level: Option<i64>,
    pub site: Option<i64>,
    pub contribution_at: Option<i64>,
    pub npc_type: Option<i32>,
}

impl Fact {
    fn new(character: i64, context: &FactContext, family: Family, at: i64, ordinal: i64, amount: BinaryAmount) -> Option<Self> {
        if context.origin != FactOrigin::Natural { return None; }
        Some(Self { character, hull: context.ship_type_id?, family, at, ordinal, amount, destination: None, security_class: None, target_player: None, mission_level: None, site: None, contribution_at: None, npc_type: None })
    }
}

fn one() -> BinaryAmount { BinaryAmount { coefficient: "1".into(), exponent: 0 } }
fn player_ship(sde: &Sde, character: i64, target: &crate::lua::events::combat::CombatEntity) -> Option<i64> {
    let target_character = target.character_id.filter(|id| *id != character)?;
    let ty = sde.types.get(target.type_id)?;
    (ty.category_id == Some(CATEGORY_SHIP) && ty.group_id != Some(GROUP_CAPSULE)).then_some(target_character)
}

pub(super) fn facts(envelope: &EventEnvelope, sde: &Sde) -> Result<Vec<Fact>, CallError> {
    if !matches!(envelope.origin.as_str(), "natural" | "server") { return Ok(Vec::new()); }
    let mut facts = Vec::new();
    match &envelope.event {
        GameEvent::NpcDestroyed { killer_id: Some(character), killer: Some(killer), npc, context, occurred_at, .. }
            if killer.character_id == Some(*character) && npc.character_id.is_none() => {
            if let Some(mut fact) = Fact::new(*character, context, Family::Npc, *occurred_at, envelope.ordinal, one()) {
                fact.npc_type = Some(npc.type_id);
                facts.push(fact);
            }
        }
        GameEvent::PlayerKillCredited { char_id, attacker, victim, final_blow: true, context, occurred_at, .. }
            if attacker.character_id == Some(*char_id) => {
            if let (Some(mut fact), Some(target)) = (Fact::new(*char_id, context, Family::Player, *occurred_at, envelope.ordinal, one()), player_ship(sde, *char_id, victim)) {
                fact.target_player = Some(target);
                facts.push(fact);
            }
        }
        GameEvent::CombatActionsApplied { char_id: Some(character), source, target, action_kind, actions, context, .. }
            if source.character_id.is_none_or(|owner| owner == *character)
                && source.item_id != target.item_id && context.ship_id != Some(target.item_id) => {
            // Only this per-action journal is consumed: aggregate repair/scramble
            // notifications would double count and cannot split old assignments.
            for (index, action) in actions.iter().enumerate() {
                let ordinal = i64::try_from(index).map_err(db_err)?;
                let mut push = |family, amount: &BinaryAmount, ewar| {
                    if amount.coefficient == "0" { return; }
                    if let Some(mut fact) = Fact::new(*character, context, family, action.occurred_at, ordinal, amount.clone()) {
                        if ewar {
                            let Some(player) = player_ship(sde, *character, target) else { return; };
                            fact.target_player = Some(player);
                            fact.amount = one();
                        }
                        facts.push(fact);
                    }
                };
                match action_kind {
                    CombatActionKind::Damage => (),
                    CombatActionKind::RemoteRepair => {
                        push(Family::Shield, &action.amounts[0], false);
                        push(Family::Armor, &action.amounts[1], false);
                    }
                    CombatActionKind::CapacitorTransfer => push(Family::Capacitor, &action.amounts[0], false),
                    CombatActionKind::CapacitorLeech => push(Family::Leech, &action.amounts[0], false),
                    CombatActionKind::CapacitorNeutralization => push(Family::Neutralize, &action.amounts[0], false),
                    CombatActionKind::TargetedJam => push(Family::Jam, &action.amounts[0], true),
                    CombatActionKind::SensorDamp => push(Family::Damp, &action.amounts[0], true),
                    CombatActionKind::StasisWeb => push(Family::Web, &action.amounts[0], true),
                    CombatActionKind::TargetPaint => push(Family::Paint, &action.amounts[0], true),
                    CombatActionKind::WarpDisruption => push(Family::Disrupt, &action.amounts[0], true),
                    CombatActionKind::WarpScramble => push(Family::Scramble, &action.amounts[0], true),
                    CombatActionKind::TrackingDisruption => push(Family::WeaponDisrupt, &action.amounts[0], true),
                }
            }
        }
        GameEvent::StargateJumped { char_id, from_system_id, to_system_id, occurred_at, context: Some(context), ship_incarnation: Some(_), .. }
        | GameEvent::WormholeEntered { char_id, from_system_id, to_system_id, occurred_at, context: Some(context), ship_incarnation: Some(_), .. }
            if from_system_id != to_system_id => {
            if let Some(mut fact) = Fact::new(*char_id, context, Family::Travel, *occurred_at, envelope.ordinal, one()) {
                let system = infinity_sde::dungeons::system_info(&sde.map, *to_system_id)
                    .ok_or_else(|| db_err(anyhow::anyhow!("adaptation destination absent from immutable map")))?;
                fact.destination = Some(*to_system_id);
                fact.security_class = if system.class == HIGH_SECURITY_CLASS { None }
                    else if system.class == LOW_SECURITY_CLASS { Some(1) } else { Some(0) };
                facts.push(fact);
            }
        }
        GameEvent::ExplorationSiteCompleted { site_id, kind, contributors, .. } => {
            let family = match kind {
                SiteKind::Relic => Family::Relic,
                SiteKind::Data => Family::Data,
                SiteKind::Combat => return Ok(facts),
            };
            for contribution in contributors {
                if !contribution.present_at_terminal { continue; }
                let Some(admitted_at) = contribution.terminal_admission_at else { continue; };
                // Eligibility is frozen by the final successful hack's actor
                // admission, not the later terminal transaction's commit time.
                if let Some(mut fact) = Fact::new(contribution.character_id, &contribution.context, family, admitted_at, envelope.ordinal, one()) {
                    fact.site = Some(*site_id);
                    fact.contribution_at = Some(contribution.occurred_at);
                    facts.push(fact);
                }
            }
        }
        GameEvent::MissionCompleted { char_id, details: Some(details), .. } => {
            if let (Some(context), Some(_), Some(true)) = (&details.context, details.accepted_at, details.is_security) {
                if let Some(mut fact) = Fact::new(*char_id, context, Family::Mission, details.occurred_at, envelope.ordinal, one()) {
                    fact.mission_level = Some(i64::from(details.agent_level));
                    facts.push(fact);
                }
            }
        }
        _ => (),
    }
    Ok(facts)
}
