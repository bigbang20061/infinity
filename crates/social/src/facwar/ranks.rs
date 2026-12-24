//! Character militia rank history for facWarMgr dashboard consumers.
//! Mirrors facWarSvc.OnStandingSet: integer raw militia-corporation standing clamped
//! to ranks 0..9, with lifetime highest rank persisted in game.fw_character_ranks.
use infinity_service::call::{db_err, notify_error, CallError};
use infinity_storage::{Executor, dao::facwar::ranks::{self as dao, Rank}};
use infinity_sde::Sde;
/// Client facWarSvc rank bounds (rank zero is the initial rank).
const HIGHEST_RANK: i64 = 9;
pub async fn get_in(ex: &(impl Executor + ?Sized), character: i64) -> Result<Vec<Rank>, CallError> {
    dao::get(ex, character).await.map_err(db_err)
}
pub async fn refresh_in(ex: &(impl Executor + ?Sized), sde: &Sde, character: i64, faction: Option<i64>) -> Result<Vec<Rank>, CallError> {
    if let Some(faction) = faction {
        let militia = sde.facwar.militia_corporation(faction).ok_or_else(|| notify_error(infinity_core::messages::faction_warfare::INVALID_FACTION))?;
        let standing = infinity_service::standings::standing(ex, character, militia).await?;
        dao::refresh(ex, character, faction, (standing as i64).clamp(0, HIGHEST_RANK)).await.map_err(db_err)?;
    }
    get_in(ex, character).await
}
