//! Durable ESS bank/output deadlines on the shared scheduler, not actor ticks.
//! Mirrors dynamicResourceSvc post-commit updates through game.jobs and ESS rows.
//! Both clocks use the same settlement kernel and market serialization as NPC
//! payouts. No polling, per-kill SQL or commit-outcome recovery is introduced.

use std::{future::Future, pin::Pin, sync::Arc};
use crate::{db::{Db, outbox::{dispatch_world, Outbox}}, scheduler::{self, Registration}, space::World};
use infinity_service::call::{db_err, CallError};
use infinity_storage::{dao::{ess::systems::{self, Row}, jobs}, jobs::Job, Executor};
use serde::{Deserialize, Serialize};

/// Persisted job kinds and identity namespaces, owned by the ESS clocks.
const AUTOPAY: &str = "ess.autopay";
const DBS: &str = "ess.dbs";

#[derive(Clone, Serialize, Deserialize)]
struct Payload { system: i64, generation: i64 }

pub fn registrations() -> [Registration; 3] {
    [scheduler::register(AUTOPAY, handle), scheduler::register(DBS, handle), super::reserve_jobs::registration()]
}

fn job(kind: &str, system: i64, generation: i64, due_at: i64) -> Result<Job, CallError> {
    Ok(Job {
        id: format!("{kind}:{system}:{generation}"), kind: kind.into(), due_at,
        payload: serde_json::to_string(&Payload { system, generation }).map_err(db_err)?,
    })
}
fn clocks(row: &Row) -> Result<[Job; 2], CallError> {
    Ok([job(AUTOPAY, row.solar_system_id, row.cycle_id, row.next_autopay_at)?,
        job(DBS, row.solar_system_id, row.dbs_period_id, row.next_dbs_at)?])
}

pub(crate) async fn schedule_in(ex: &(impl Executor + ?Sized), row: &Row) -> Result<(), CallError> {
    for job in clocks(row)? { scheduler::schedule(ex, &job).await.map_err(db_err)?; }
    super::reserve_jobs::schedule_in(ex, row).await?;
    Ok(())
}

/// Startup preserves active leases/retry times and only creates missing or dead jobs.
pub(super) async fn seed_in(ex: &(impl Executor + ?Sized), row: &Row, now: i64) -> Result<(), CallError> {
    for job in clocks(row)? { jobs::seed(ex, &job, now).await.map_err(db_err)?; }
    super::reserve_jobs::seed_in(ex, row, now).await?;
    Ok(())
}

pub(crate) async fn audience(world: &World, system: i64) -> Vec<i64> {
    world.with(system, |actor| actor.pilots().filter_map(|ball| ball.char_id).collect()).await.unwrap_or_default()
}

fn handle(db: Db, world: Arc<World>, claimed: Job) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: Payload = serde_json::from_str(&claimed.payload)?;
        anyhow::ensure!(claimed.kind == AUTOPAY || claimed.kind == DBS, "invalid ESS clock kind");
        anyhow::ensure!(claimed.id == format!("{}:{}:{}", claimed.kind, payload.system, payload.generation), "invalid ESS clock identity");
        if world.sde().ess.systems().binary_search(&payload.system).is_err() { return Ok(()); }
        let _market = infinity_economy::market::lock().await;
        let audience = Arc::new(audience(&world, payload.system).await);
        let now = infinity_core::time::filetime_now();
        let is_autopay = claimed.kind == AUTOPAY;
        let result: Result<(), CallError> = db.transaction(|tx, outbox: &mut Outbox| {
            let payload = payload.clone();
            let audience = audience.clone();
            Box::pin(async move {
                let Some(mut row) = systems::lock(tx, payload.system).await.map_err(db_err)? else { return Ok(()); };
                let (generation, due) = if is_autopay {
                    (row.cycle_id, row.next_autopay_at)
                } else { (row.dbs_period_id, row.next_dbs_at) };
                // A stale generation never changes a later period or deposits.
                if generation != payload.generation || due > now { return Ok(()); }
                let old_output = row.dbs_output_ppm;
                if super::settlement::advance_in(tx, outbox, &mut row, now, &infinity_config::game().ess).await? {
                    super::settlement::save_in(tx, outbox, &mut row, old_output, &audience).await?;
                }
                Ok(())
            })
        }, |(), outbox| {
            let world = world.clone();
            async move {
                scheduler::wake();
                dispatch_world((), outbox, &world)
            }
        }).await;
        result.map_err(|error| anyhow::anyhow!("ESS deadline settlement failed: {error:?}"))
    })
}
