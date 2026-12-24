//! Immutable historical resource context, including unknown archived provenance.
//! Runtime Lua serialization remains with the consumer; natural eligibility never
//! promotes an unknown or administrative counterparty into a natural source.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum FactOrigin { Natural, Gm, Qa, Unknown }
impl FactOrigin {
    pub fn as_str(self) -> &'static str {
        match self { Self::Natural => "natural", Self::Gm => "gm", Self::Qa => "qa", Self::Unknown => "unknown" }
    }
    /// A natural interaction requires both frozen sources to be natural.
    /// Administrative provenance is never erased by a natural counterparty.
    pub fn combine(self, other: Self) -> Self {
        match (self, other) {
            (Self::Gm, _) | (_, Self::Gm) => Self::Gm,
            (Self::Qa, _) | (_, Self::Qa) => Self::Qa,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Natural, Self::Natural) => Self::Natural,
        }
    }
}

impl std::str::FromStr for FactOrigin {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "natural" => Ok(Self::Natural), "gm" => Ok(Self::Gm),
            "qa" => Ok(Self::Qa), "unknown" => Ok(Self::Unknown),
            _ => Err("invalid fact origin"),
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct FactContext {
    pub corporation_id: Option<i64>, pub alliance_id: Option<i64>, pub faction_id: Option<i64>,
    pub ship_id: Option<i64>, pub ship_type_id: Option<i32>, pub system_id: Option<i64>,
    pub station_id: Option<i64>, pub origin: FactOrigin,
}

/// Historical cause of a loyalty-point mutation, retained in serialized resource facts.
#[derive(Copy, Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum LoyaltyReason { MissionReward, FactionWarfare, GmAdjustment, StorePurchase, ChipExchange, DailyReward, DailyCompletion }

/// Historical daily-goal completion cause; serialized variant names are durable.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum CompletionReason { Natural, Paid, Qa, Derived }

/// Exact settlement facts, captured by the market transaction rather than inferred from a wallet delta.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MarketFillDetails {
    pub fill_id: i64,
    pub buyer_issuer_id: Option<i64>,
    pub seller_issuer_id: Option<i64>,
    pub buyer_owner_id: i64,
    pub seller_owner_id: i64,
    pub buyer_wallet_key: i32,
    pub seller_wallet_key: i32,
    pub regional: bool,
    pub gross: infinity_core::isk::IskAmount,
    pub sales_tax: infinity_core::isk::IskAmount,
    pub occurred_at: i64,
}

/// Actual consumed inputs, not the quantities originally requested for reprocessing.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReprocessedInput { pub type_id: i32, pub quantity: i64 }

/// Actual output types of one successful delivered industry job.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IndustryOutput { pub type_id: i32, pub quantity: i64 }

/// Issuing agent metadata frozen when the mission is successfully completed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MissionCompletionDetails {
    pub agent_division: i64,
    pub agent_level: i32,
    pub agent_faction: i64,
    pub occurred_at: i64,
    /// Acceptance occurrence, scoped by character, issuing agent and mission template.
    /// Missing historical fields remain unknown rather than becoming natural facts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<FactContext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_security: Option<bool>,
}

/// Classification of the existing exploration instance's successful terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SiteKind { Combat, Data, Relic }
