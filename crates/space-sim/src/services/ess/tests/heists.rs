//! Real ESS heists through essMgr, live scene membership and durable pulse jobs.
//! Mirrors dynamicResourceSvc and ESS transaction-history consumers. Fixtures use
//! real SDE, game.items and game.ess_*; no client host or market sale is exercised.
use super::fixture::*;
use crate::{services::inventory::hold_storage::{self, HoldCapacity}, space::ess::Bank};
use infinity_core::{consts::FLAG_CARGO, isk::IskAmount, time::filetime_ticks_from_seconds};
use infinity_service::call::CallError;
use infinity_storage::dao::{ess::{contributions, history}, items::loading::{self, ItemQuery}, jobs};
use marshal::Value;

// Encrypted bond type IDs and face values from SDE, in descending denomination.
const BONDS: [(i32, i128); 4] = [(55932, 1_000_000_000), (55933, 100_000_000), (55930, 10_000_000), (55931, 1_000_000)];
const BOND_CENTS: i128 = 1_000_000;
const BOND_VOLUME: f64 = 0.01;
const BOUNTY_CENTS: i128 = 10_000_000_003;

async fn bonds(f: &Fixture, owner: i64, ship: i64) -> i128 {
    loading::load_items(&f.f.db, ItemQuery::LocationOwner(ship, owner)).await.unwrap()
        .iter().filter(|item| item.flag_id == FLAG_CARGO).map(|item| {
            BONDS.iter().find(|(kind, _)| *kind == item.type_id)
                .map_or(0, |(_, cents)| cents * i128::from(item.quantity))
        }).sum()
}

fn refused(result: Result<Value, CallError>) {
    assert!(matches!(result, Err(CallError::User { .. })), "business refusal must reach the client as UserError: {result:?}");
}

async fn links(f: &Fixture, bank: Bank) -> Vec<crate::space::ess::Link> {
    f.f.world.with(f.system, move |s| s.ess_links(bank)).await.unwrap()
}

// Tick the existing actor in one-second increments, below its catch-up clamp.
// Destiny current_time never decreases when the next ordinary wall tick arrives.
// The final tick authorizes terminals against the newly reached simulation time.
async fn advance(f: &Fixture, deadline: i64) {
    advance_world(&f.f.world, f.system, deadline).await;
}

async fn advance_world(world: &std::sync::Arc<crate::space::World>, system: i64, deadline: i64) {
    world.with(system, move |s| {
        while s.ess_now() < deadline { s.tick(s.now_ms() + 1_000); }
        s.tick(s.now_ms());
        assert!(s.ess_now() >= deadline);
    }).await.unwrap();
}

async fn place(f: &Fixture, ship: i64, clearance: f64) {
    let bank = f.row().await.ess_item_id;
    let point = f.f.world.with(f.system, move |s| {
        let bank = s.sampled_ball(bank).unwrap();
        let hull = s.sampled_ball(ship).unwrap();
        [bank.pos[0] + f64::from(bank.radius) + f64::from(hull.radius) + clearance, bank.pos[1], bank.pos[2]]
    }).await.unwrap();
    assert!(crate::services::ship::transition_fixture::place_stopped(&f.f.world, f.system, ship, point).await);
}

async fn capacity(f: &Fixture, ship: i64) -> HoldCapacity {
    f.f.world.with(f.system, move |s| {
        s.with_combat_fit(ship, |fit, _, _| HoldCapacity::capture(fit, FLAG_CARGO)).unwrap().unwrap()
    }).await.unwrap()
}

async fn seed_cargo(f: &Fixture, owner: i64, ship: i64, kind: i32, quantity: i64) {
    assert!(quantity > 0);
    f.f.db.execute("INSERT INTO game.items (type_id,owner_id,location_id,flag_id,quantity,singleton) VALUES ($1,$2,$3,$4,$5,false)",
        &[&kind, &owner, &ship, &FLAG_CARGO, &quantity]).await.unwrap();
}

async fn pulse(f: &Fixture, world: &std::sync::Arc<crate::space::World>) {
    let row = f.row().await;
    let id = format!("ess.reserve:{}:{}:{}", f.system, row.reserve_last_pulse_at.unwrap(), row.reserve_pulses_remaining);
    let job = jobs::lock_job(&f.f.db, &id).await.unwrap().expect("unlock/preceding pulse schedules the real next job");
    advance_world(world, f.system, job.due_at).await;
    let handler = super::super::timers::registrations().into_iter().find(|r| r.kind == job.kind).unwrap().handler;
    handler(f.f.db.clone(), world.clone(), job.clone()).await.unwrap();
    // Scheduler redelivery of the original durable job must not issue again.
    let after = f.row().await;
    handler(f.f.db.clone(), world.clone(), job).await.unwrap();
    let repeated = f.row().await;
    assert_eq!((repeated.reserve_bank_isk, repeated.reserve_pulses_remaining), (after.reserve_bank_isk, after.reserve_pulses_remaining));
}

async fn select(f: &mut Fixture, character: i64, ship: i64) {
    // Both fixture pilots belong to the authenticated fixture account.
    let selected = infinity_storage::dao::characters::selection::selected(&f.f.db, character, f.f.account).await.unwrap().unwrap();
    f.f.client.session.apply(vec![("charid", Value::Int(character)), ("shipid", Value::Int(ship)),
        ("corpid", Value::Int(selected.corporation_id)), ("allianceid", selected.alliance_id.map(Value::Int).unwrap_or(Value::None))]);
    f.f.client.binding = Some(f.f.world.with(f.system, move |s| {
        assert_eq!(s.pilot_ball(character).unwrap().id, ship);
        s.pilot_binding(character).cloned().expect("selected pilot owns a real retained binding")
    }).await.unwrap());
    let online = infinity_core::session::OnlineSession::from_session(&f.f.client.session).unwrap();
    f.f.world.set_online_session(character, Some(online));
}

async fn bind_other(f: &Fixture, character: i64, ship: i64,
    sender: tokio::sync::mpsc::UnboundedSender<(String, Vec<Value>)>) -> std::sync::Arc<crate::space::containment::PilotBinding> {
    // Character selection requires the full location, not just the drone fixture's system.
    let system = f.f.sde.map.system(f.system).unwrap();
    infinity_storage::dao::characters::ship::location(&f.f.db, character, f.system,
        system.constellation_id.unwrap(), system.region_id.unwrap()).await.unwrap();
    let kind = f.f.world.ball(f.system, ship).await.unwrap().type_id;
    let ty = f.f.sde.types.get(kind).unwrap();
    assert!(f.f.sde.typelists.contains(infinity_core::consts::ess::LINKABLE_TYPES_LIST, kind, ty.group_id, ty.category_id));
    f.f.world.register_pilot(character, sender.clone());
    let binding = f.f.world.bind_pilot(character, sender, None, None).unwrap();
    f.f.world.with(f.system, move |s| {
        s.rebind_retained_pilot(character, ship);
        assert!(s.pilot_binding(character).is_some());
    }).await.unwrap();
    binding
}

#[tokio::test]
#[ignore = "requires fresh dedicated INFINITY_TEST_DATABASE_URL with real SDE and external flock; run exact in its own process"]
async fn main_heist_links_interrupts_and_issues_conserving_bonds() {
    let delay = crate::tests::init_config().ess.autopayment_interval_seconds;
    let mut f = Fixture::new_with_autopay_delay(delay).await;
    let result = crate::tests::catch_scenario(async {
        let (owner, ship) = (f.f.owner, f.f.ship);
        let (other, other_ship) = f.f.add_pilot().await;
        f.other = Some(other);
        let (sender, _other_notices) = tokio::sync::mpsc::unbounded_channel();
        let _other_binding = bind_other(&f, other, other_ship, sender).await;
        let initial = f.row().await;
        let gate = initial.gate_item_id.unwrap();
        let bank = initial.ess_item_id;
        let data = f.rpc("essMgr", "GetDataForClientSolarSystem", &[]).await;
        assert_eq!(field(&data, "essID"), &Value::Int(bank));
        assert_eq!(field(&data, "beaconID"), &Value::Int(initial.beacon_item_id.unwrap()));
        f.rpc("dynamicResourceCacheMgr", "GetDynamicResourceSettings", &[]).await;
        assert!(!f.f.world.with(f.system, move |s| s.same_bubble(gate, bank)).await.unwrap(), "outer gate and bank must occupy independent native bubbles");
        let point = f.f.world.with(f.system, move |s| {
            let gate = s.sampled_ball(gate).unwrap();
            let hull = s.sampled_ball(ship).unwrap();
            [gate.pos[0] + f64::from(gate.radius) + f64::from(hull.radius) + 1_000.0, gate.pos[1], gate.pos[2]]
        }).await.unwrap();
        assert!(crate::services::ship::transition_fixture::place_stopped(&f.f.world, f.system, ship, point).await);
        f.f.world.observe(f.system, f.f.client.login.client_id, ship, f.f.client.destiny_tx.clone()).await.unwrap();
        let outside = f.f.world.with(f.system, move |s| (s.visible_to(owner, gate), s.visible_to(owner, bank))).await.unwrap();
        assert_eq!(outside, (true, false), "the outer pilot cannot resolve the bank's surface distance");
        f.rpc("keeper", "ActivateAccelerationGate", &[Value::Int(gate)]).await;
        tokio::time::timeout(WAIT, async {
            loop {
                if f.f.world.with(f.system, move |s| s.ball(ship).is_some_and(|ball| ball.mode != crate::space::MODE_WARP)
                    && s.same_bubble(ship, bank)).await.unwrap() { break; }
                assert!(f.f.world.after(f.system, 100).await);
            }
        }).await.expect("real acceleration-gate warp reaches the inner bank");
        assert!(f.f.world.with(f.system, move |s| s.visible_to(owner, bank)).await.unwrap());
        place(&f, ship, 1_000.0).await;
        place(&f, other_ship, 2_000.0).await;
        f.pool(owner, f.system, BOUNTY_CENTS).await;
        f.pool(other, f.system, BOUNTY_CENTS + 17).await;
        f.settle(owner).await;
        f.settle(other).await;
        let before = f.row().await;
        let weights = contributions::list(&f.f.db, f.system, before.cycle_id).await.unwrap();
        let personal = balance(&f.f.db, owner).await;
        let corporate = corporate_balance(&f.f.db, f.corporation).await;
        assert_eq!(f.rpc("essMgr", "AttemptLinkToMainBank", &[]).await, Value::None);
        let active = links(&f, Bank::Main).await;
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].character, owner);
        assert_eq!(active[0].completes - active[0].started, filetime_ticks_from_seconds(360));
        select(&mut f, other, other_ship).await;
        refused(rpc(&mut f.f.client, "essMgr", "AttemptLinkToMainBank", &[]).await);
        select(&mut f, owner, ship).await;
        assert_eq!(f.rpc("essMgr", "RequestMainBankUnlink", &[]).await, Value::None);
        let notice = f.next_notice("OnMainBankPlayerLinkDisconnected").await;
        assert_eq!(field(&notice[0], "reason"), &Value::Int(0));
        assert_eq!(f.rpc("essMgr", "RequestMainBankUnlink", &[]).await, Value::None);
        assert_eq!(f.row().await.main_bank_isk, before.main_bank_isk);
        assert_eq!(bonds(&f, owner, ship).await, 0);
        assert!(history::thefts(&f.f.db, f.system, false).await.unwrap().is_empty());

        assert_eq!(f.rpc("essMgr", "AttemptLinkToMainBank", &[]).await, Value::None);
        place(&f, ship, 11_000.0).await;
        let notice = f.next_notice("OnMainBankPlayerLinkDisconnected").await;
        assert_eq!(field(&notice[0], "reason"), &Value::Int(1));
        refused(rpc(&mut f.f.client, "essMgr", "AttemptLinkToMainBank", &[]).await);
        assert_eq!(f.row().await.main_bank_isk, before.main_bank_isk);
        assert_eq!(bonds(&f, owner, ship).await, 0);
        place(&f, ship, 1_000.0).await;
        assert_eq!(f.rpc("essMgr", "AttemptLinkToMainBank", &[]).await, Value::None);
        let link = links(&f, Bank::Main).await.pop().unwrap();
        let data = f.rpc("essMgr", "GetDataForClientSolarSystem", &[]).await;
        assert_eq!(field(field(&data, "mainBankLink"), "completesAt"), &Value::Int(link.completes));
        let room = hold_storage::room(&f.f.db, &f.f.sde, owner, &capacity(&f, ship).await).await.unwrap();
        let mut slots = room.units(&f.f.sde, FLAG_CARGO, BONDS[0].0, false, i64::MAX).unwrap();
        let bp = i128::from(infinity_config::game().ess.main_theft_payout_basis_points);
        assert_eq!(bp, 8_000);
        let mut budget = before.main_bank_isk.cents() * bp / 10_000;
        let mut expected = 0;
        for (_, face) in BONDS {
            let count = (budget / face).min(i128::from(slots));
            expected += count * face;
            budget -= count * face;
            slots -= count as i64;
        }
        assert!(expected > 0);
        advance(&f, link.completes - filetime_ticks_from_seconds(1)).await;
        assert_eq!(bonds(&f, owner, ship).await, 0, "no early payment");
        advance(&f, link.completes).await;
        f.next_notice("OnMainBankPlayerHackSuccess").await;
        let after = f.row().await;
        let issued = bonds(&f, owner, ship).await;
        assert_eq!(issued, expected);
        let destroyed = (issued * (10_000 - bp) / bp).min(before.main_bank_isk.cents() - issued);
        assert_eq!(before.main_bank_isk.cents(), after.main_bank_isk.cents() + issued + destroyed);
        assert!(after.main_bank_isk.cents() > 0, "sub-denomination remainder stays in the bank");
        assert_eq!(after.next_autopay_at, before.next_autopay_at);
        assert_eq!(after.reserve_bank_isk, before.reserve_bank_isk);
        assert_eq!(balance(&f.f.db, owner).await, personal, "theft is cargo, not wallet credit");
        assert_eq!(corporate_balance(&f.f.db, f.corporation).await, corporate);
        assert!(links(&f, Bank::Main).await.is_empty());
        let thefts = history::thefts(&f.f.db, f.system, false).await.unwrap();
        assert_eq!(thefts.len(), 1);
        assert_eq!((thefts[0].character_id, thefts[0].amount.cents()), (owner, issued));
        let Value::List(wire_history) = f.rpc("essMgr", "GetMainBankTheftsForClientSolarSystem", &[]).await else { panic!("main theft history list"); };
        assert_eq!(wire_history.len(), 1);
        assert_eq!(field(&wire_history[0], "characterID"), &Value::Int(owner));
        assert_eq!(field(&wire_history[0], "amount"), &Value::Float(IskAmount::from_cents(issued).unwrap().wire_isk()));
        let scaled = contributions::list(&f.f.db, f.system, after.cycle_id).await.unwrap();
        for weight in weights {
            let expected = weight.amount.cents() * after.main_bank_isk.cents() / before.main_bank_isk.cents();
            assert_eq!(scaled.iter().find(|w| w.character_id == weight.character_id).map_or(0, |w| w.amount.cents()), expected);
        }
        assert!(scaled.iter().all(|weight| weight.amount.cents() > 0), "zero contribution weights are deleted");

        // Voluntary eject is a real ship transition; an otherwise funded bank
        // must refuse the resulting capsule without touching either asset.
        f.pool(owner, f.system, BOUNTY_CENTS).await;
        f.settle(owner).await;
        let funded = f.row().await;
        f.f.call("ship", "Eject", &[]).await.unwrap();
        let capsule = f.f.client.session.int("shipid").unwrap();
        f.f.ship = capsule;
        let kind = f.f.world.ball(f.system, capsule).await.unwrap().type_id;
        assert_eq!(f.f.sde.types.get(kind).unwrap().group_id, Some(infinity_core::consts::GROUP_CAPSULE));
        refused(rpc(&mut f.f.client, "essMgr", "AttemptLinkToMainBank", &[]).await);
        assert_eq!(f.row().await.main_bank_isk, funded.main_bank_isk);
        assert_eq!(bonds(&f, owner, ship).await, issued);
        assert_eq!(bonds(&f, owner, capsule).await, 0);
    }).await;
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires fresh dedicated INFINITY_TEST_DATABASE_URL with real SDE and external flock; run exact in its own process"]
async fn main_heist_due_autopay_wins_without_zero_theft_or_bonds() {
    let mut f = Fixture::new_with_autopay_delay(359).await;
    let result = crate::tests::catch_scenario(async {
        let (owner, ship) = (f.f.owner, f.f.ship);
        place(&f, ship, 1_000.0).await;
        f.pool(owner, f.system, BOUNTY_CENTS).await;
        f.settle(owner).await;
        let before = f.row().await;
        let wallet = balance(&f.f.db, owner).await.cents() + corporate_balance(&f.f.db, f.corporation).await.cents();
        assert_eq!(f.rpc("essMgr", "AttemptLinkToMainBank", &[]).await, Value::None);
        let link = links(&f, Bank::Main).await.pop().unwrap();
        assert!(link.completes >= before.next_autopay_at, "both deadlines are due in the same completion authorization");
        advance(&f, link.completes).await;
        f.next_notice("OnMainBankPlayerLinkDisconnected").await;
        let after = f.row().await;
        assert_eq!(after.main_bank_isk, IskAmount::ZERO);
        assert_eq!(after.reserve_bank_isk, before.reserve_bank_isk);
        assert_eq!(after.cycle_id, before.cycle_id + 1);
        assert_eq!(bonds(&f, owner, ship).await, 0);
        assert!(links(&f, Bank::Main).await.is_empty());
        assert!(history::thefts(&f.f.db, f.system, false).await.unwrap().is_empty());
        assert!(contributions::list(&f.f.db, f.system, before.cycle_id).await.unwrap().is_empty());
        let after_wallet = balance(&f.f.db, owner).await.cents() + corporate_balance(&f.f.db, f.corporation).await.cents();
        assert_eq!(after_wallet - wallet, before.main_bank_isk.cents());
        refused(rpc(&mut f.f.client, "essMgr", "AttemptLinkToMainBank", &[]).await);
    }).await;
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}

#[tokio::test]
#[ignore = "requires fresh dedicated INFINITY_TEST_DATABASE_URL with real SDE and external flock; run exact in its own process"]
async fn reserve_heist_keys_links_curve_full_cargo_and_cross_system_protection() {
    let mut f = Fixture::new_with_autopay_delay(crate::tests::init_config().ess.autopayment_interval_seconds).await;
    let result = crate::tests::catch_scenario(async {
        let (owner, ship) = (f.f.owner, f.f.ship);
        let (other, other_ship) = f.f.add_pilot().await;
        f.other = Some(other);
        let (sender, mut other_notices) = tokio::sync::mpsc::unbounded_channel();
        let _other_binding = bind_other(&f, other, other_ship, sender).await;
        place(&f, ship, 1_000.0).await;
        place(&f, other_ship, 2_000.0).await;
        let correct = *f.f.sde.ess.reserve_keys(f.system).iter().find(|&&kind| f.f.sde.ess.reserve_key(f.system, kind).unwrap().total_pulses == 15).unwrap();
        let wrong = f.f.sde.ess.systems().iter().flat_map(|&system| f.f.sde.ess.reserve_keys(system))
            .copied().find(|&kind| f.f.sde.ess.reserve_key(f.system, kind).is_none()).unwrap();
        seed_cargo(&f, owner, ship, i32::try_from(correct).unwrap(), 2).await;
        seed_cargo(&f, owner, ship, i32::try_from(wrong).unwrap(), 1).await;
        f.pool(owner, f.system, 1_000_000_000_003).await;
        f.settle(owner).await;
        let before = f.row().await;
        let inventory = loading::load_items(&f.f.db, ItemQuery::LocationOwner(ship, owner)).await.unwrap();
        refused(rpc(&mut f.f.client, "essMgr", "RequestUnlockReserveBank", &[Value::Int(wrong)]).await);
        let unchanged = loading::load_items(&f.f.db, ItemQuery::LocationOwner(ship, owner)).await.unwrap();
        assert_eq!(inventory.iter().map(|i| (i.item_id, i.quantity)).collect::<Vec<_>>(), unchanged.iter().map(|i| (i.item_id, i.quantity)).collect::<Vec<_>>());
        assert_eq!(f.row().await.reserve_bank_isk, before.reserve_bank_isk);
        assert_eq!(f.rpc("essMgr", "RequestUnlockReserveBank", &[Value::Int(correct)]).await, Value::None);
        let opened = f.row().await;
        assert_eq!((opened.reserve_pulses_total, opened.reserve_pulses_remaining, opened.unlocker_char_id), (15, 15, Some(owner)));
        let details = f.rpc("dynamicResourceCacheMgr", "GetESSSystemDetails", &[Value::Int(f.system)]).await;
        assert_eq!((field(&details, "totalPulses"), field(&details, "reserveTimeChosen"), field(&details, "reserveTimeWindowState")), (&Value::Int(15), &Value::Int(600), &Value::Int(1)));
        let cargo = loading::load_items(&f.f.db, ItemQuery::LocationOwner(ship, owner)).await.unwrap();
        assert_eq!(cargo.iter().filter(|i| i64::from(i.type_id) == correct).map(|i| i.quantity).sum::<i64>(), 1);
        assert_eq!(f.rpc("essMgr", "IsClientLinkedToReserveBank", &[]).await, Value::Bool(false));
        assert!(links(&f, Bank::Reserve).await.is_empty(), "unlock never implicitly links");
        pulse(&f, &f.f.world).await;
        let empty = f.row().await;
        assert_eq!(empty.reserve_pulses_remaining, 14);
        assert_eq!(empty.reserve_bank_isk, before.reserve_bank_isk);
        assert!(history::thefts(&f.f.db, f.system, true).await.unwrap().is_empty());

        // Seed ordinary cargo, not bonds, to fill the second real fitted hold.
        let filler = f.f.sde.types.iter().find(|ty| ty.published == Some(true) && !BONDS.iter().any(|(kind, _)| *kind == ty.type_id)
            && infinity_service::item_volume::item_volume(&f.f.sde, ty.type_id, false, 1, None).is_ok_and(|v| v == BOND_VOLUME)
            && crate::services::inventory::holds::accepts(&f.f.sde, FLAG_CARGO, ty.type_id)).unwrap().type_id;
        let room = hold_storage::room(&f.f.db, &f.f.sde, other, &capacity(&f, other_ship).await).await.unwrap();
        let units = room.units(&f.f.sde, FLAG_CARGO, filler, false, i64::MAX).unwrap();
        seed_cargo(&f, other, other_ship, filler, units).await;
        assert_eq!(f.rpc("essMgr", "AttemptLinkToReserveBank", &[]).await, Value::None);
        f.next_notice("OnESSReserveBankLinkNotification").await;
        while let Ok((name, _)) = other_notices.try_recv() {
            assert_ne!(name, "OnESSReserveBankLinkNotification", "link notice is private to the linking pilot");
        }
        select(&mut f, other, other_ship).await;
        assert_eq!(f.rpc("essMgr", "AttemptLinkToReserveBank", &[]).await, Value::None);
        select(&mut f, owner, ship).await;
        let linked = links(&f, Bank::Reserve).await;
        assert_eq!(linked.iter().map(|link| link.character).collect::<Vec<_>>(), [owner, other].into_iter().collect::<std::collections::BTreeSet<_>>().into_iter().collect::<Vec<_>>());
        let details = f.rpc("dynamicResourceCacheMgr", "GetESSSystemDetails", &[Value::Int(f.system)]).await;
        assert_eq!(field(&details, "activeLinks"), &Value::Int(2));
        let labels = f.f.world.with(f.system, move |s| s.ess_safe_logoff_conditions(owner, ship)).await.unwrap();
        assert!(labels.contains(&infinity_core::messages::safe_logoff::CONDITION_LINKED_TO_ESS));
        assert!(labels.contains(&infinity_core::messages::safe_logoff::CONDITION_UNLOCKED_RESERVE_BANK));
        pulse(&f, &f.f.world).await;
        let paid = f.row().await;
        // Pulse 2 of 15: peak=10, curve=15M*(2/10)^2=600K ISK;
        // two actual links split 300K each, but only one has cargo room.
        assert_eq!(bonds(&f, owner, ship).await, 30_000_000);
        assert_eq!(bonds(&f, other, other_ship).await, 0);
        assert_eq!(before.reserve_bank_isk.cents() - paid.reserve_bank_isk.cents(), 30_000_000);
        let thefts = history::thefts(&f.f.db, f.system, true).await.unwrap();
        assert_eq!(thefts.len(), 1);
        assert_eq!((thefts[0].character_id, thefts[0].amount.cents()), (owner, 30_000_000));
        let Value::List(wire_history) = f.rpc("essMgr", "GetReserveBankTheftsForClientSolarSystem", &[]).await else { panic!("reserve theft history list"); };
        assert_eq!(wire_history.len(), 1);
        assert_eq!(field(&wire_history[0], "characterID"), &Value::Int(owner));
        assert_eq!(field(&wire_history[0], "amount"), &Value::Float(IskAmount::from_cents(30_000_000).unwrap().wire_isk()));
        tokio::time::timeout(WAIT, async {
            loop { let (name, args) = other_notices.recv().await.unwrap(); capture("notification", "", &name, &args, None); if name == "OnEssReserveBankInventoryFull" { assert!(args.is_empty()); break; } }
        }).await.unwrap();
        while let Ok((name, _)) = f.notices.try_recv() { assert_ne!(name, "OnEssReserveBankInventoryFull", "full cargo notice is recipient-only"); }
        assert_eq!(f.rpc("essMgr", "RequestReserveBankUnlink", &[]).await, Value::None);
        f.next_notice("OnReserveBankPlayerLinkDisconnected").await;
        while let Ok((name, args)) = other_notices.try_recv() {
            if name == "OnReserveBankPlayerLinkDisconnected" {
                assert_ne!(field(&args[0], "characterID"), &Value::Int(owner), "disconnect notice is private to the disconnected pilot");
            }
        }
        select(&mut f, other, other_ship).await;
        assert_eq!(f.rpc("essMgr", "RequestReserveBankUnlink", &[]).await, Value::None);
        select(&mut f, owner, ship).await;
        let destination = f.f.sde.map.systems().find(|s| f.f.sde.ess.systems().binary_search(&s.solar_system_id).is_err()
            && s.constellation_id.is_some() && s.region_id.is_some()).unwrap().solar_system_id;
        crate::services::ship::transition_fixture::transfer(&mut f.f.client, destination, [0.0; 3]).await.unwrap();
        f.f.system = destination;
        let labels = f.f.world.with(destination, move |s| s.ess_safe_logoff_conditions(owner, ship)).await.unwrap();
        assert!(labels.contains(&infinity_core::messages::safe_logoff::CONDITION_UNLOCKED_RESERVE_BANK));
        assert!(!labels.contains(&infinity_core::messages::safe_logoff::CONDITION_LINKED_TO_ESS));
        refused(rpc(&mut f.f.client, "essMgr", "AttemptLinkToMainBank", &[]).await);
        // A fresh World restores the durable window, not the departed pilots'
        // online links. Its real jobs continue spending empty minute pulses.
        let remaining = f.row().await;
        let recovered = crate::space::World::new(f.f.db.clone(), f.f.sde.clone(), 1);
        super::super::initialize::run(&f.f.db, &f.f.sde).await.unwrap();
        recovered.system(f.system).await.unwrap();
        assert!(recovered.with(f.system, |s| s.ess_links(Bank::Reserve).is_empty()).await.unwrap());
        let restored = f.row().await;
        assert_eq!((restored.reserve_last_pulse_at, restored.reserve_pulses_remaining, restored.unlocker_char_id),
            (remaining.reserve_last_pulse_at, remaining.reserve_pulses_remaining, Some(owner)));
        while f.row().await.reserve_pulses_remaining > 0 {
            f.rpc("dynamicResourceCacheMgr", "GetESSSystemDetails", &[Value::Int(f.system)]).await;
            pulse(&f, &recovered).await;
        }
        let closed = f.row().await;
        assert_eq!(closed.reserve_bank_isk, paid.reserve_bank_isk, "unlinked windows spend pulses, not money");
        assert_eq!((closed.reserve_pulses_total, closed.reserve_active_links, closed.unlocker_char_id, closed.vault_open), (0, 0, None, false));
        let details = f.rpc("dynamicResourceCacheMgr", "GetESSSystemDetails", &[Value::Int(f.system)]).await;
        assert_eq!((field(&details, "totalPulses"), field(&details, "reserveTimeChosen"), field(&details, "reserveTimeWindowState")), (&Value::Int(0), &Value::Int(0), &Value::Int(0)));
        assert!(links(&f, Bank::Reserve).await.is_empty());
        let labels = f.f.world.with(destination, move |s| s.ess_safe_logoff_conditions(owner, ship)).await.unwrap();
        assert!(!labels.contains(&infinity_core::messages::safe_logoff::CONDITION_UNLOCKED_RESERVE_BANK));
        assert_eq!(history::thefts(&f.f.db, f.system, true).await.unwrap().len(), 1);
        assert_eq!(closed.main_bank_isk, before.main_bank_isk);
        assert!(closed.reserve_bank_isk.cents() >= BOND_CENTS);
    }).await;
    f.cleanup().await;
    if let Err(panic) = result { std::panic::resume_unwind(panic); }
}
