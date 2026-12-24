//! First-lethal orbital loss. Private invCache.py stacks leave game.items' orbital
//! subtree before the standard wreck draw. No ship replacement or insurance.
use std::sync::Arc;
use crate::{
    db::{Db, outbox::{Outbox, dispatch_world}},
    services::{crimewatch::asset_report::Report, customs, ship::loss::{self, manifest}},
    space::{World, combat::{CombatPhase, FirstLethalSnapshot}},
};
use infinity_service::call::{CallError, db_err};
use infinity_storage::dao::{customs::GANTRY, items::{persistent_debris, ship}};

fn stale() -> CallError {
    db_err(infinity_storage::Error::StaleSnapshot("orbital loss changed"))
}

pub(super) async fn settle_loss(
    db: Db, world: Arc<World>, system: i64, snapshot: Arc<FirstLethalSnapshot>,
) -> Result<(), CallError> {
    let (id, generation, token) = (snapshot.item_id, snapshot.generation, snapshot.token);
    let current = move |actor: &crate::space::System| {
        actor.combat_membership_generation(id) == Some(generation)
            && actor.combat_phase(id) == Some(CombatPhase::Dying { token })
            && actor.is_customs(id)
    };
    let result = async {
        let _gate = world.lock_condition_snapshot(system).await.map_err(db_err)?;
        let frame = world.with(system, move |actor| {
            current(actor).then(|| crate::space::snapshot::capture_fact_checkpoint(actor))
        }).await.flatten().ok_or_else(stale)?
            .map_err(|error| db_err(anyhow::anyhow!("orbital loss checkpoint: {error:?}")))?;
        let kind = snapshot.kind.ok_or_else(stale)?;
        let policy = crate::lua::content_policy("ship_loss")?;
        let definitions = policy.ship_loss().ok_or_else(stale)?;
        let probability = definitions.drop_probability();
        let lifetime = definitions.debris_lifetime_seconds();
        let seed = rand::random::<u64>();
        let written = db.transaction(|tx, outbox: &mut Outbox| {
            let (sde, snapshot, frame) = (world.sde().clone(), snapshot.clone(), frame.clone());
            Box::pin(async move {
                let corporations = crate::services::projects::progress::frame_corporations(frame.as_deref());
                let actors = crate::services::projects::progress::frame_actors(frame.as_deref());
                infinity_storage::dao::projects::admission::source(tx, &corporations, &actors).await.map_err(db_err)?;
                customs::destroy(tx, outbox, &sde, id).await?;
                let items = loss::lock_loss_items(tx, &sde, id, None, None, None, None, &[]).await?.ok_or_else(stale)?;
                let root = items.locks.row(id).ok_or_else(stale)?;
                if root.type_id != kind || root.owner_id != snapshot.owner_id || root.location_id != system {
                    return Err(stale());
                }
                // Never report, destroy or drop an unreturned private stack.
                for row in items.locks.rows() {
                    if row.location_id == id && (kind != GANTRY || row.flag_id != customs::bays::MATERIAL_FLAG) {
                        return Err(stale());
                    }
                }
                let written = crate::services::combat::checkpoint_conditions_in(tx, outbox, system, &[], frame.as_deref()).await?;
                let cargo = manifest::Manifest::capture(tx, &sde, &items.locks, id, &[], seed, probability).await?;
                let report = cargo.report(id);
                let kill = Report::capture(&snapshot).write_in(tx, outbox, &sde, system, snapshot.owner_id,
                    id, kind, &report, snapshot.lethal_at).await?;
                let wreck = manifest::create_debris(tx, &sde, id, kind, snapshot.owner_id, system,
                    snapshot.position, snapshot.lethal_at, kill, &snapshot.loot_rights, lifetime,
                    snapshot.victim_context.faction_id).await?.ok_or_else(stale)?;
                ship::delete_lost(tx, id, &cargo.retained()).await.map_err(db_err)?;
                cargo.move_drops(tx, &sde, wreck.root).await?;
                if let Some(damage) = &snapshot.pending_damage { damage.append(outbox); }
                Ok(written)
            })
        }, |value, outbox| async { dispatch_world(value, outbox, &world) }).await?;
        world.with(system, move |actor| {
            if let Some(frame) = frame { frame.acknowledge(actor, &written); }
        }).await;
        Ok(())
    }.await;
    // A failed dispatch or uncertain commit is not proof of rollback. The
    // persistent wreck is created atomically with the root deletion.
    if result.is_err() {
        match persistent_debris::by_source(&db, id).await {
            Ok(Some(_)) => (),
            Ok(None) => {
                world.with(system, move |actor| actor.restore_known_rollback(id, token, generation)).await;
                return result;
            }
            Err(_) => {
                super::release_loss(&world, system, &snapshot).await;
                return result;
            }
        }
    }
    let removed = world.with(system, move |actor| {
        if !current(actor) { return false; }
        actor.destroy_ball(id);
        actor.forget_customs(id);
        actor.finalize_dying(id, token, generation);
        true
    }).await.unwrap_or(false);
    if removed { super::forget_target(&world, id); }
    if let Err(error) = world.converge_loss_debris(id).await {
        tracing::warn!(id, %error, "committed orbital wreck publication failed");
    }
    crate::scheduler::wake();
    result
}
