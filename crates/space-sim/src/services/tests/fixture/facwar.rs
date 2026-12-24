//! Exact-owner teardown for faction-warfare service fixtures.
//! Cancels owned deadlines before deleting their character or organization rows;
//! immutable root identities follow their item foreign key, and seeded systems remain.
use infinity_storage::{dao::jobs, Error, Executor};

pub(crate) async fn owner(ex: &(impl Executor + ?Sized), kind: i64, id: i64) -> Result<(), Error> {
    if kind == 1 {
        jobs::cancel(ex, &infinity_social::facwar::membership::job_id(id)).await?;
        ex.execute("DELETE FROM game.fw_character_ranks WHERE character_id = $1", &[&id]).await?;
        ex.execute("DELETE FROM game.fw_character_enlistments WHERE character_id = $1", &[&id]).await?;
    } else {
        jobs::cancel(ex, &infinity_social::facwar::organizations::job_id(id)).await?;
        ex.execute("DELETE FROM game.fw_organization_enlistments WHERE owner_id = $1", &[&id]).await?;
    }
    ex.execute("DELETE FROM game.fw_statistics WHERE owner_kind = $1 AND owner_id = $2", &[&kind, &id]).await?;
    Ok(())
}
