//! ESS notifications and the one committed bank-to-scene projection.
//! Mirrors dynamicResourceSvc.py and essNotificationAdapter.py. Reserve link,
//! disconnect and full-cargo notices are private; public data uses current actor
//! links. All ledger changes reach this adapter through the shared outbox.
use std::sync::Arc;
use crate::{db::outbox::{Outbox, dispatch_world}, space::{World, ess::{Bank, Link}}};
use infinity_service::call::{CallError, db_err};
use infinity_storage::dao::ess::systems::{self, Row};
use marshal::Value;

pub(crate) fn publish(world: &World, row: Row) {
    super::reserve::publish_index(&row);
    world.post(row.solar_system_id, move |s| {
        if s.ess_row().is_none_or(|old| old.revision > row.revision) { return; }
        s.ess_update(row);
        changed(s);
    });
}

pub(crate) fn changed(s: &crate::space::System) {
    let Some(row) = s.ess_row() else { return; };
    let mut links = s.ess_links(Bank::Main);
    links.extend(s.ess_links(Bank::Reserve));
    let data = super::wire::data(row, &links);
    for character in s.pilots().filter_map(|ball| ball.char_id) {
        s.notify_pilot(character, "OnSystemESSDataChanged", vec![Value::Int(row.solar_system_id), data.clone()]);
    }
}

pub(super) fn linked(outbox: &mut Outbox, row: &Row, link: &Link, audience: &[i64]) {
    let event = if link.bank == Bank::Reserve { "OnESSReserveBankLinkNotification" } else { "OnESSMainBankLinkNotification" };
    if link.bank == Bank::Reserve {
        outbox.notify_pilot(link.character, event, vec![Value::Int(row.solar_system_id)]);
    } else {
        for &character in audience { outbox.notify_pilot(character, event, vec![Value::Int(row.solar_system_id)]); }
    }
}

pub(super) fn result(row: &Row, link: &Link, reason: Option<i64>) -> Value {
    let mut fields = vec![("solarSystemID", Value::Int(row.solar_system_id)), ("characterID", Value::Int(link.character))];
    if link.bank == Bank::Main { fields.push(("linkID", Value::Int(link.id))); }
    if let Some(reason) = reason { fields.push(("reason", Value::Int(reason))); }
    Value::dict(fields)
}

pub(super) fn disconnected(outbox: &mut Outbox, row: &Row, link: &Link, reason: i64, audience: &[i64]) {
    let payload = vec![result(row, link, Some(reason))];
    if link.bank == Bank::Reserve {
        outbox.notify_pilot(link.character, "OnReserveBankPlayerLinkDisconnected", payload);
    } else {
        for &character in audience { outbox.notify_pilot(character, "OnMainBankPlayerLinkDisconnected", payload.clone()); }
        if !audience.contains(&link.character) { outbox.notify_pilot(link.character, "OnMainBankPlayerLinkDisconnected", payload); }
    }
}

/// The actor has already removed this exact link. No old link can be revived.
pub(crate) async fn disconnect(world: Arc<World>, expected: Row, link: Link, reason: i64) {
    let _market = infinity_economy::market::lock().await;
    let system = expected.solar_system_id;
    if let Err(error) = disconnect_locked(&world, expected, link, reason).await {
        tracing::warn!(system, ?error, "ESS disconnect publication failed");
    }
}

pub(super) async fn disconnect_locked(world: &Arc<World>, expected: Row, link: Link, reason: i64) -> Result<(), CallError> {
    let system = expected.solar_system_id;
    let audience = super::timers::audience(world, system).await;
    let (count, replacement) = world.with(system, {
        let character = link.character;
        move |s| {
            let links = s.ess_links(Bank::Reserve);
            let replacement = links.iter().find(|current| current.character == character).cloned();
            (links.len() as i64, replacement)
        }
    }).await.unwrap_or((0, None));
    world.db().transaction(|tx, outbox: &mut Outbox| {
        let (link, audience, replacement) = (link.clone(), audience.clone(), replacement.clone());
        Box::pin(async move {
            let Some(mut row) = systems::lock(tx, system).await.map_err(db_err)? else { return Ok(()); };
            row.reserve_active_links = count;
            disconnected(outbox, &row, &link, reason, &audience);
            // An automatic disconnect may have queued before a later successful
            // relink. Deliver both in order so the client's private bool is current.
            if link.bank == Bank::Reserve {
                if let Some(replacement) = replacement { linked(outbox, &row, &replacement, &audience); }
            }
            let output = row.dbs_output_ppm;
            super::settlement::save_in(tx, outbox, &mut row, output, &audience).await
        })
    }, |(), outbox| async { dispatch_world((), outbox, world) }).await
}
