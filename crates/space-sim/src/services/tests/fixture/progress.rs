//! Exact-incarnation cleanup for characterless combat-event test fixtures.
//! Deletes only captured progress events and their deliveries; no gameplay policy.
use infinity_storage::Error;

/// Remove characterless combat events for exact captured entity incarnations.
pub(crate) async fn cleanup_entity_progress(tx: &crate::db::Transaction<'_>, entities: &[(i64, String)]) -> Result<Vec<String>, Error> {
    let mut ids_all = Vec::new();
    for (item, incarnation) in entities {
        let rows = tx.query("SELECT event_id::text AS id FROM game.progress_events WHERE subject_character_id IS NULL AND kind IN ('DamageApplied', 'RemoteRepairApplied', 'WarpScrambleApplied', 'CombatActionsApplied') AND (payload->kind->'target'->>'item_id')::bigint=$1 AND payload->kind->'target'->'incarnation'=$2::text::jsonb", &[item, incarnation]).await?;
        let ids: Vec<String> = rows.iter().map(|row| row.get("id")).collect();
        tx.execute("DELETE FROM game.progress_deliveries WHERE event_id::text=ANY($1)", &[&ids]).await?;
        let deleted = tx.execute("DELETE FROM game.progress_events WHERE event_id::text=ANY($1)", &[&ids]).await?;
        assert_eq!(deleted as usize, ids.len(), "captured entity events were not all removed");
        ids_all.extend(ids);
    }
    Ok(ids_all)
}
