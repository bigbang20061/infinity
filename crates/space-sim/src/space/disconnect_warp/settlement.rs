//! Final disconnected-hull boundary, outside the actor and without an economy lock.
//! Reuses the condition/fact, loaded-ammunition and NPC-bounty checkpoint writers.
//! One guarded ACID transaction owns the departure; no proof or retry machine.

use super::*;
use infinity_storage::dao::{characters, items};

pub(super) async fn settle(departure: Arc<Departure>) -> Result<(), CallError> {
    let world = departure.world.upgrade().ok_or_else(|| CallError::Internal(anyhow::anyhow!("world stopped")))?;
    let system = departure.system;
    let ship = departure.ship;
    let held = match super::super::system::boarding::quiesce_ship_loaded(&world, system, &[ship]).await {
        Ok(held) => held,
        Err(super::super::system::boarding::LoadedQuiesceRefusal::Busy) => {
            world.with(system, move |s| rearm(s, departure)).await;
            return Ok(());
        }
        Err(super::super::system::boarding::LoadedQuiesceRefusal::Stopped) =>
            return Err(CallError::Internal(anyhow::anyhow!("disconnect actor stopped"))),
    };
    let ship_hold = world.lock_ship(ship).await;
    let gate = world.lock_condition_snapshot(system).await.map_err(db_err)?;
    let plan = departure.clone();
    let admitted = world.with(system, move |s| {
        if !s.disconnect_current(&plan) { return false; }
        // A hit or a self-destruct may have arrived while awaiting the locks.
        let until = crate::services::crimewatch::safe_logoff::combat_until(plan.identity.char_id);
        if until > time::filetime_now() || s.self_destructs.contains_key(&ship)
            || s.ball(ship).is_some_and(|ball| ball.mode != super::super::MODE_STOP)
            || s.combat_phase(ship) != Some(super::super::combat::CombatPhase::Live) {
            s.disconnects.residents.get_mut(&ship).unwrap().settling = false;
            schedule(s, plan, until.max(time::filetime_now() + time::filetime_ticks_from_seconds(BUSY_SECONDS)));
            return false;
        }
        let Some(position) = s.ball(ship).map(|ball| ball.pos) else { return false };
        let Some(mut transition) = s.begin_condition_transitions(&[ship]) else {
            rearm(s, plan);
            return false;
        };
        transition.held_loaded = Some(held);
        s.defer_condition_transition(transition, move |mut transition| async move {
            let Some(world) = plan.world.upgrade() else { return };
            let (token, snapshot) = transition.entries[0].clone();
            let facts = transition.facts.clone();
            let mut held = transition.held_loaded.take();
            let mut bounties = None;
            let mut executed = false;
            let result = async {
                let character = plan.identity.char_id;
                // Only the admitted final boundary resolves old bounty receipts.
                // A recurring busy timer never reaches these database helpers.
                for receipt in world.with(system, move |s| s.bounty_pending_receipts(Some(character))).await.unwrap_or_default() {
                    let outcome = crate::services::bounty::npc::resolve_receipt(&plan.db, &receipt).await?;
                    let _ = receipt.settle(&world, outcome).await;
                }
                bounties = world.with(system, move |s| s.capture_npc_bounties(Some(character))).await
                    .ok_or_else(|| CallError::Internal(anyhow::anyhow!("disconnect actor stopped")) )??;
                if let Some(hold) = held.as_mut() { hold.may_execute(); }
                executed = true;
                plan.db.transaction(|tx, outbox: &mut crate::db::outbox::Outbox| {
                let snapshot = snapshot.clone();
                let facts = facts.clone();
                let bounties = bounties.clone();
                let character = plan.identity.char_id;
                let user = plan.user;
                Box::pin(async move {
                    characters::selection::lock_character(tx, character).await.map_err(db_err)?;
                    if !infinity_storage::dao::combat::victim_current(tx, character, ship, system).await.map_err(db_err)? {
                        return Err(CallError::Internal(anyhow::anyhow!("disconnected hull no longer current")));
                    }
                    let written = crate::space::system::boarding::transitions::checkpoint(
                        tx, outbox, system, std::slice::from_ref(&snapshot), facts.as_deref()).await?;
                    if let Some(receipt) = bounties { receipt.write_in(tx).await?; }
                    if items::positions::save(tx, ship, &position).await.map_err(db_err)? != 1 {
                        return Err(CallError::Internal(anyhow::anyhow!("disconnected hull position not saved")));
                    }
                    characters::selection::logoff(tx, character).await.map_err(db_err)?;
                    outbox.event(crate::lua::events::GameEvent::CharacterLoggedOff { user_id: user, char_id: character });
                    Ok(written)
                })
                }, |written, outbox| async move { Ok((written, outbox)) }).await
            }.await;
            match result {
                Ok((written, outbox)) => {
                    if let Some(receipt) = bounties { let _ = receipt.acknowledge(&world).await; }
                    let committed = world.with(system, move |s| {
                        if let Some(facts) = facts { facts.acknowledge(s, &written); }
                        s.commit_combat_transition(ship, token) && s.remove_ball(ship).is_some()
                    }).await.unwrap_or(false);
                    if let Some(hold) = held.take() {
                        crate::services::combat::loaded::commit_disposition(&world, system, hold).await;
                    }
                    if !committed { tracing::warn!(ship, "disconnect checkpoint publication changed membership"); }
                    if let Err(error) = crate::db::outbox::dispatch_world((), outbox, &world) {
                        tracing::warn!(?error, "disconnect outbox dispatch failed");
                    }
                }
                Err(error) => {
                    if let Some(receipt) = bounties {
                        let _ = receipt.settle(&world, crate::services::bounty::npc::checkpoint::CheckpointOutcome::Unchanged).await;
                    }
                    if let Some(hold) = held.take() {
                        if executed {
                            crate::services::combat::loaded::unknown_disposition(&plan.db, &world, system, hold).await;
                        }
                    }
                    world.with(system, move |s| {
                        s.cancel_combat_transition(ship, token, snapshot.generation);
                        if s.disconnect_current(&plan) { s.disconnects.residents.get_mut(&ship).unwrap().settling = false; }
                    }).await;
                    tracing::warn!(?error, ship, "disconnect checkpoint failed; hull retained");
                }
            }
            drop(gate);
            drop(ship_hold);
        })
    }).await.unwrap_or(false);
    if !admitted {
        let plan = departure;
        world.with(system, move |s| {
            if s.disconnect_current(&plan) { s.disconnects.residents.get_mut(&ship).unwrap().settling = false; }
        }).await;
    }
    Ok(())
}
