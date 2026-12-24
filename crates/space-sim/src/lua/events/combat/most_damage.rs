//! Selects all controlling players tied for maximum accepted effective damage.
//! This server-authored attribution rule has no client protocol mirror. Inputs are
//! immutable kill participants; no tables, sessions or runtime handles are used.
//! Victims, mismatched character identities and zero damage receive no credit;
//! final-blow priority and faction-specific eligibility are not applied here.

use std::{cmp::Ordering, collections::BTreeMap};
use infinity_core::binary_amount::ExactBinarySum;
use super::KillParticipant;

/// Aggregate accepted positive effective damage by controlling character before
/// choosing winners. Different ships/drones for one character are not competitors.
/// All tied winners are returned in ascending character ID order.
pub fn players(participants: &[KillParticipant], victim: i64) -> anyhow::Result<Vec<i64>> {
    let mut totals = BTreeMap::<i64, ExactBinarySum>::new();
    for participant in participants {
        if participant.character_id == victim || participant.entity.character_id != Some(participant.character_id)
            || participant.damage.coefficient == "0" { continue; }
        totals.entry(participant.character_id).or_default().add_amount(&participant.damage)?;
    }
    let Some(maximum) = totals.values().max_by(|a, b| a.cmp_amount(b)) else { return Ok(Vec::new()); };
    Ok(totals.iter().filter(|(_, amount)| amount.cmp_amount(maximum) == Ordering::Equal).map(|(&id, _)| id).collect())
}
