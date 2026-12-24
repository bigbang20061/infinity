//! Persisted rank history for facWarMgr character dashboard queries.
//! Uses game.fw_character_ranks; standing evaluation belongs to the lower service.
use crate::{Error, Executor};
#[derive(Clone, Debug)]
pub struct Rank { pub faction_id: i64, pub current_rank: i64, pub highest_rank: i64 }
impl Rank {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { faction_id: row.get("faction_id"), current_rank: row.get("current_rank"), highest_rank: row.get("highest_rank") }
    }
}
pub async fn get(ex: &(impl Executor + ?Sized), character: i64) -> Result<Vec<Rank>, Error> {
    Ok(ex.query("SELECT faction_id,current_rank,highest_rank FROM game.fw_character_ranks WHERE character_id=$1 ORDER BY faction_id", &[&character]).await?.iter().map(Rank::from_row).collect())
}
pub async fn refresh(ex: &(impl Executor + ?Sized), character: i64, faction: i64, rank: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.fw_character_ranks(character_id,faction_id,current_rank,highest_rank) VALUES($1,$2,$3,$3) ON CONFLICT(character_id,faction_id) DO UPDATE SET current_rank=$3,highest_rank=GREATEST(game.fw_character_ranks.highest_rank,$3)", &[&character,&faction,&rank]).await?;
    Ok(())
}
