//! Committed achievement-relevant facts: shared DTO Lua projections and structural validation.
//! Business completion remains with each original transaction and actor lifecycle;
//! these helpers neither query storage nor infer missing historical facts.
use super::{GameEvent, fields::LuaField};
use infinity_service::facts::{IndustryOutput, MarketFillDetails, MissionCompletionDetails, ReprocessedInput, SiteKind};
use mlua::{Lua, Value};

/// A committed successful hack, retained until the site's once-only terminal.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SiteContribution {
    pub character_id: i64,
    pub container_id: i64,
    pub occurred_at: i64,
    pub context: infinity_service::facts::FactContext,
    pub present_at_terminal: bool,
    /// Eligibility is frozen at final hack admission, not at database commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminal_admission_at: Option<i64>,
}

macro_rules! record {
    ($ty:ty { $($field:ident),* $(,)? }) => {
        impl LuaField for $ty {
            fn value(&self, lua: &Lua) -> mlua::Result<Value> {
                let table = lua.create_table()?;
                $(super::fields::set_field(lua, &table, stringify!($field), &self.$field)?;)*
                Ok(Value::Table(table))
            }
        }
    };
}
record!(MarketFillDetails { fill_id, buyer_issuer_id, seller_issuer_id, buyer_owner_id, seller_owner_id, buyer_wallet_key, seller_wallet_key, regional, gross, sales_tax, occurred_at });
record!(IndustryOutput { type_id, quantity });
record!(ReprocessedInput { type_id, quantity });
record!(MissionCompletionDetails { agent_division, agent_level, agent_faction, occurred_at, accepted_at, context, is_security });
record!(SiteContribution { character_id, container_id, occurred_at, context, present_at_terminal, terminal_admission_at });
impl LuaField for SiteKind {
    fn value(&self, lua: &Lua) -> mlua::Result<Value> {
        let name = match self { Self::Combat => "Combat", Self::Data => "Data", Self::Relic => "Relic" };
        Ok(Value::String(lua.create_string(name)?))
    }
}

pub(crate) fn validate(event: &GameEvent) -> anyhow::Result<()> {
    use anyhow::ensure;
    if let GameEvent::StargateJumped { ship_id, to_system_id, context: Some(context), .. }
        | GameEvent::WormholeEntered { ship_id, to_system_id, context: Some(context), .. } = event {
        ensure!(context.ship_id == Some(*ship_id) && context.ship_type_id.is_some_and(|id| id > 0)
            && context.system_id == Some(*to_system_id) && context.station_id.is_none(), "invalid historical arrival hull");
    }
    match event {
        GameEvent::AbyssalRunCompleted { char_id, run_id, mode_id, tier, weather, occurred_at } => {
            ensure!(*char_id > 0 && *run_id > 0 && (1..=3).contains(mode_id)
                && (0..=6).contains(tier) && *weather > 0 && *occurred_at > 0, "invalid completed Abyss run");
        }
        GameEvent::MarketOrderFilled { quantity, price, details: Some(details), .. } => {
            ensure!(details.fill_id > 0 && details.occurred_at > 0 && details.buyer_owner_id > 0 && details.seller_owner_id > 0
                && details.buyer_issuer_id.is_none_or(|id| id > 0) && details.seller_issuer_id.is_none_or(|id| id > 0)
                && *quantity > 0 && price.checked_mul(*quantity) == Some(details.gross)
                && details.sales_tax >= infinity_core::isk::IskAmount::ZERO && details.sales_tax <= details.gross,
                "invalid market fill details");
        }
        GameEvent::MissionCompleted { details: Some(details), .. } => {
            ensure!(details.agent_division > 0 && details.agent_level > 0 && details.agent_faction > 0 && details.occurred_at > 0,
                "invalid completed mission details");
        }
        GameEvent::StargateJumped { gate_id, .. } => ensure!(gate_id.is_none_or(|id| id > 0), "invalid departure stargate"),
        GameEvent::ItemsReprocessed { inputs, .. } => {
            ensure!(inputs.iter().all(|input| input.type_id > 0 && input.quantity > 0), "invalid consumed reprocessing inputs");
        }
        GameEvent::IndustryJobCompleted { char_id, delivered_by, job_id, owner_id, successful_runs, outputs, occurred_at, .. } => {
            ensure!(*char_id > 0 && *delivered_by > 0 && *job_id > 0 && *owner_id > 0 && *successful_runs > 0 && *occurred_at > 0
                && outputs.iter().all(|output| output.type_id > 0 && output.quantity > 0), "invalid completed industry job");
        }
        GameEvent::EpicArcCompleted { char_id, arc_id, faction_id, occurred_at } => {
            ensure!(*char_id > 0 && *arc_id > 0 && faction_id.is_none_or(|id| id > 0) && *occurred_at > 0, "invalid completed epic arc");
        }
        GameEvent::ExplorationSiteEntered { char_id, site_id, dungeon_type, archetype, system_id, occurred_at } => {
            ensure!(*char_id > 0 && *site_id > 0 && *dungeon_type > 0 && archetype.is_none_or(|id| id > 0) && *system_id > 0 && *occurred_at > 0,
                "invalid exploration site entry");
        }
        GameEvent::ExplorationSiteCompleted { site_id, dungeon_type, archetype, participants, contributors, system_id, occurred_at, .. } => {
            ensure!(*site_id > 0 && *dungeon_type > 0 && archetype.is_none_or(|id| id > 0) && *system_id > 0 && *occurred_at > 0
                && participants.iter().all(|id| *id > 0) && participants.windows(2).all(|pair| pair[0] < pair[1])
                && contributors.iter().all(|contribution| contribution.character_id > 0 && contribution.container_id > 0
                    && contribution.occurred_at > 0 && contribution.occurred_at <= *occurred_at
                    && contribution.context.ship_id.is_some_and(|id| id > 0)
                    && contribution.context.ship_type_id.is_some_and(|id| id > 0)
                    && contribution.context.system_id == Some(*system_id)
                    && contribution.terminal_admission_at.is_none_or(|admitted| admitted > 0 && admitted <= *occurred_at)
                    && (!contribution.present_at_terminal || contribution.terminal_admission_at.is_some_and(|admitted| contribution.occurred_at <= admitted))),
                "invalid completed exploration site");
        }
        GameEvent::DuelAccepted { duel_id, challenger_id, challenged_id, challenge_expires_at, engagement_expires_at, occurred_at } => {
            ensure!(!duel_id.is_empty() && *challenger_id > 0 && *challenged_id > 0 && challenger_id != challenged_id
                && *occurred_at > 0 && challenge_expires_at > occurred_at && engagement_expires_at > occurred_at, "invalid accepted duel");
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn metadata(event: &GameEvent) -> Option<(i64, &infinity_service::facts::FactContext)> {
    match event {
        GameEvent::IndustryJobCompleted { occurred_at, context, .. } => Some((*occurred_at, context)),
        GameEvent::StargateJumped { occurred_at, context: Some(context), .. }
        | GameEvent::WormholeEntered { occurred_at, context: Some(context), .. } => Some((*occurred_at, context)),
        GameEvent::MissionCompleted { details: Some(details), .. } => details.context.as_ref().map(|context| (details.occurred_at, context)),
        _ => None,
    }
}

#[cfg(all(test, feature = "tests-storage"))]
mod tests;
