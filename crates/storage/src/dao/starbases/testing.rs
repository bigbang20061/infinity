//! Read-only assertions for the transactional tower loss fixture.
use crate::{Error, Executor};
use tokio_postgres::Row;

pub struct TerminalReport {
    pub kill: i64,
    pub blob: String,
}
impl TerminalReport {
    fn from_row(row: &Row) -> Self {
        Self { kill: row.get("kill_id"), blob: row.get("blob") }
    }
}

pub async fn terminal_report(ex: &(impl Executor + ?Sized), tower: &super::Tower) -> Result<TerminalReport, Error> {
    let row = ex.query_one("SELECT kill_id, blob FROM game.killmails WHERE victim_item_id=$1
        AND victim_id=$2 AND victim_corp_id=$2 AND victim_ship_type::integer=$3
        AND victim_character_id IS NULL AND report_kind=$4 AND final_char_id IS NULL",
        &[&tower.item_id, &tower.corp_id, &tower.type_id, &super::super::killmails::REPORT_UNPILOTED_ASSET]).await?;
    Ok(TerminalReport::from_row(&row))
}

pub async fn terminal_alerts(ex: &(impl Executor + ?Sized), pilot: i64, corp: i64) -> Result<i64, Error> {
    Ok(ex.query_one("SELECT count(*) AS total FROM game.notifications WHERE receiver_id=$1
        AND sender_id=$2 AND type_id=75 AND data::jsonb->>'hullValue' IS NULL
        AND data::jsonb->>'aggressorID' IS NULL", &[&pilot, &corp]).await?.get("total"))
}
