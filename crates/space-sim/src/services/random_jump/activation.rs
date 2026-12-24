//! Deployment RPC: boundary validation, one guarded inventory debit and source
//! trace publication. Mirrors randomJumpMgr.ActivateRandomJumpFilament. The
//! existing loaded hold and condition transition freeze every admitted hull;
//! one owned actor worker retains the gates through transaction publication.
//! There is no teleport at this stage and no refund timer or restart recovery.
use infinity_service::call::db_err;
use infinity_storage::dao::items::npc_loot;
use crate::{db::outbox::Outbox, services::combat::loaded::LoadedHolds,
    space::system::boarding::{self, TransitionShipHold}};
use super::*;

pub(super) async fn activate(c: &mut Client, call: &Call<'_>) -> CallResult {
    let anchor = OnlineSession::from_session(&c.session).ok_or_else(|| failure(Code::ShipNotFound, []))?;
    if anchor.station_id.is_some() { return Err(failure(Code::ShipIsDocked, [anchor.character_id])); }
    let source = anchor.system_id.ok_or_else(|| failure(Code::ShipIsDocked, [anchor.character_id]))?;
    let ship = anchor.ship_id.ok_or_else(|| failure(Code::ShipNotFound, []))?;
    let item_id = if call.args.len() == 1 { call.args[0].as_int() } else { None }
        .ok_or_else(|| failure(Code::KeyNotFound, []))?;
    let (item, attributes, trace_type) = item::read(c, item_id, &anchor).await?;
    let spool_seconds = attributes.spool_seconds.ok_or_else(|| CallError::Internal(anyhow::anyhow!("unexpired filament spool duration missing")))?;
    // Validate the complete destination set before spending, but activity and the
    // actual random draw belong to the later owner click.
    destination::candidates(&c.sde, source, anchor.character_id, &attributes)?;
    let (fleet, members) = admission::select(c, &anchor, &attributes).await?;
    admission::boundary(c, &members, &attributes).await?;
    let ships: Vec<_> = members.iter().filter_map(|member| member.expected.ship_id).collect();
    let armed = LoadedHolds::arm(&c.world, &ships.iter().map(|ship| (source, *ship)).collect::<Vec<_>>(), unavailable()).await?;
    let ship_hold = c.world.lock_ships(&ships).await;
    let holds = LoadedHolds::lock(&c.world, armed, unavailable()).await?;
    let id = npc_loot::reserve_ids(&c.db, 1).await.map_err(db_err)?[0];
    let (ready, expires) = trace::deadlines(spool_seconds);
    let sde = c.sde.clone();
    let (record, ball, capacities, transition) = c.world.with(source, move |s| {
        let position = s.sample_position(ship).ok_or_else(|| failure(Code::ShipNotFound, []))?;
        let (capacities, mut transition) = admission::fleet_commit(fleet.as_ref(), &members, || {
            let capacities = admission::live(s, &sde, &members, &attributes, position, None)?;
            let transition = s.begin_condition_transitions(&ships).ok_or_else(unavailable)?;
            Ok((capacities, transition))
        })?;
        transition.ship_hold = Some(TransitionShipHold::Many(ship_hold));
        let record = trace::Record { id, owner: anchor.character_id, source, attributes, fleet, members: Arc::new(members), position, spool_seconds, ready, expires };
        let ball = trace::ball(&sde, &record, trace_type)?;
        Ok::<_, CallError>((record, ball, capacities, transition))
    }).await.ok_or_else(unavailable)??;
    let world = c.world.clone();
    let db = c.db.clone();
    let sender = c.notify_tx.clone();
    let (reply, receipt) = tokio::sync::oneshot::channel();
    let accepted = c.world.with(source, move |s| {
        s.defer_condition_transition(transition, move |mut transition| async move {
            let snapshots: Arc<Vec<_>> = Arc::new(transition.entries.iter().map(|(_, snapshot)| snapshot.clone()).collect());
            let facts = transition.facts.clone();
            let input = Arc::new((record.members.clone(), item, capacities, record.attributes.clone()));
            let states = snapshots.clone();
            let publication_states = snapshots.clone();
            let publication_facts = facts.clone();
            let tokens: Vec<_> = transition.entries.iter().map(|(token, snapshot)| (snapshot.item_id, *token, snapshot.generation)).collect();
            let sde = world.sde().clone();
            let mut holds = holds;
            holds.may_execute();
            let result = db.transaction(|tx, outbox: &mut Outbox| {
                let input = input.clone();
                let states = states.clone();
                let facts = facts.clone();
                let sde = sde.clone();
                Box::pin(async move {
                    let written = boarding::transitions::checkpoint(tx, outbox, source, &states, facts.as_deref()).await?;
                    admission::cargo_in(tx, &sde, &input.0, &input.2).await?;
                    item::debit_in(tx, outbox, &input.1, &input.3).await?;
                    Ok::<_, CallError>(written)
                })
            }, |written, outbox| {
                let world = world.clone();
                async move {
                    let published = world.with(source, move |s| {
                        if let Some(facts) = publication_facts { facts.acknowledge(s, &written); }
                        // Thaw and acknowledge the same captured generations; the
                        // caller's worker still retains every physical hull gate.
                        for (ship, token, generation) in tokens {
                            s.cancel_combat_transition(ship, token, generation);
                        }
                        for state in publication_states.iter().filter(|state| written.saved(state.item_id)) {
                            s.acknowledge_condition(state.item_id, state.generation, state.revision);
                        }
                        trace::publish(s, record, ball);
                    }).await;
                    if published.is_none() { return Err(CallError::Internal(anyhow::anyhow!("source actor stopped after filament deployment commit"))); }
                    crate::db::outbox::dispatch_sender((), outbox, &world, Some(&sender))
                }
            }).await;
            // A failed transaction leaves its trace unpublished and every ship
            // at source. The existing hold owner handles committed absolutes.
            if result.is_err() {
                let tokens: Vec<_> = transition.entries.iter().map(|(token, snapshot)| (snapshot.item_id, *token, snapshot.generation)).collect();
                world.with(source, move |s| { for (ship, token, generation) in tokens { s.cancel_combat_transition(ship, token, generation); } }).await;
            }
            let result = holds.finish(&db, &world, result, &[]).await;
            transition.release_ship_guards();
            let _ = reply.send(result);
        })
    }).await.unwrap_or(false);
    if !accepted { return Err(unavailable()); }
    // Owned work remains alive even when the initiating socket closes.
    c.wait_conduit(receipt).await.map_err(|_| unavailable())??;
    Ok(Value::None)
}
