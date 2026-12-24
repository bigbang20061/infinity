//! Durable enlistment deadline adapters; no polling or actor timers.
//! Payloads are authored by the sole lower organization/membership authority.
use crate::{db::{Db, outbox::{Outbox, dispatch_world}}, scheduler, space::World};
use infinity_storage::jobs::Job;
use std::{future::Future, pin::Pin, sync::Arc};
use serde::Deserialize;
#[derive(Deserialize)] struct Organization { owner: i64, expected_due: i64 }
#[derive(Deserialize)] struct Cooldown { character: i64, expected_due: i64 }
pub(crate) fn registration() -> scheduler::Registration { scheduler::register(infinity_social::facwar::organizations::JOB_KIND, organization) }
pub(crate) fn cooldown_registration() -> scheduler::Registration { scheduler::register(infinity_social::facwar::membership::JOB_KIND, cooldown) }
fn organization(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output=anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: Organization = serde_json::from_str(&job.payload)?;
        let now = infinity_core::time::filetime_now();
        let _law = crate::services::crimewatch::law::fence(&world).write_owned().await;
        db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move {
            infinity_social::facwar::organizations::transition_in(tx, outbox, payload.owner, payload.expected_due, now).await
        }), |value, outbox| std::future::ready(dispatch_world(value, outbox, &world))).await.map_err(|e| anyhow::anyhow!("{e:?}"))
    })
}
fn cooldown(db: Db, world: Arc<World>, job: Job) -> Pin<Box<dyn Future<Output=anyhow::Result<()>> + Send>> {
    Box::pin(async move {
        let payload: Cooldown = serde_json::from_str(&job.payload)?;
        let now = infinity_core::time::filetime_now();
        db.transaction(|tx, outbox: &mut Outbox| Box::pin(async move {
            infinity_social::facwar::membership::clear_cooldown_in(tx, outbox, payload.character, payload.expected_due, now).await
        }), |value, outbox| std::future::ready(dispatch_world(value, outbox, &world))).await.map_err(|e| anyhow::anyhow!("{e:?}"))
    })
}
