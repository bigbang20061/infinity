//! Historical faction warfare counter recording for future combat/capture consumers.
//! Uses frozen FactContext ownership and game.fw_statistics UTC buckets; does not
//! manufacture events or look up present-day membership for a historical event.
use infinity_core::{consts::WARFARE_FACTIONS, time::filetime_day_start};
use infinity_service::{call::{db_err, notify_error, CallError}, facts::FactContext};
use infinity_storage::{Executor, dao::facwar::statistics as dao};

pub async fn record_in(ex: &(impl Executor + ?Sized), character: i64, faction: i64, kills: i64, victory_points: i64, occurred_at: i64, context: &FactContext) -> Result<(), CallError> {
    if character <= 0 || !WARFARE_FACTIONS.contains(&faction) || kills < 0 || victory_points < 0 || context.faction_id != Some(faction) {
        return Err(notify_error(infinity_core::messages::faction_warfare::INVALID_FACTION));
    }
    if kills == 0 && victory_points == 0 { return Ok(()); }
    let day = filetime_day_start(occurred_at);
    dao::add(ex, day, dao::CHARACTER, character, faction, kills, victory_points).await.map_err(db_err)?;
    if let Some(corporation) = context.corporation_id { dao::add(ex, day, dao::CORPORATION, corporation, faction, kills, victory_points).await.map_err(db_err)?; }
    if let Some(alliance) = context.alliance_id { dao::add(ex, day, dao::ALLIANCE, alliance, faction, kills, victory_points).await.map_err(db_err)?; }
    Ok(())
}
