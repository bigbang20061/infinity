//! Roll back the terminal branch of the live billing fixture so it can also
//! exercise subsequent reinforcement, arrears, recovery and moon reuse.
use super::*;
use crate::db::Db;
use dao::items::{creation, persistent_debris, transfers};
use infinity_core::consts::TYPE_CARGO_CONTAINER;

#[test]
fn only_the_correct_bay_rolls_and_units_are_conserved() {
    let mut item = Item { item_id: 41, type_id: 42, owner_id: 43, location_id: 44,
        flag_id: 0, quantity: 101, singleton: false, group_id: 0, category_id: 0,
        custom_info: None, binding_owner: None };
    for (ty, flag, legal) in [(42, 0, true), (42, SECONDARY, false), (43, 0, false),
        (reinforcement::STRONTIUM, 0, false), (reinforcement::STRONTIUM, SECONDARY, true)] {
        item.type_id = ty;
        item.flag_id = flag;
        for probability in [0.0, 0.5, 1.0] {
            let line = draw(&item, 42, 73, probability);
            assert_eq!(line.is_some(), legal);
            if let Some(line) = line {
                assert_eq!(line.dropped + line.destroyed, item.quantity);
                if probability == 0.0 { assert_eq!(line.dropped, 0); }
                if probability == 1.0 { assert_eq!(line.destroyed, 0); }
            }
        }
    }
}

pub(in crate::services::starbases) async fn terminal(db: &Db, sde: &Arc<Sde>, id: i64,
    pilot: i64, block: i32, charter: i32, cost: i64) {
    let row = store::get(db, id, false).await.unwrap().unwrap();
    let before = store::testing::terminal_alerts(db, pilot, row.corp_id).await.unwrap();
    let result: Result<(), CallError> = db.transaction(|tx, out: &mut Outbox| {
        let sde = sde.clone();
        Box::pin(async move {
            let mut tower = store::get(tx, id, true).await.unwrap().unwrap();
            let corp = tower.corp_id;
            let now = now_ms();
            // Force exactly one payment within the alert throttle interval.
            let old = jobs::Deadline::of(&tower).unwrap().id();
            scheduler::cancel(tx, &old).await.unwrap();
            tower.due_ms = Some(now);
            tower.version = store::save(tx, &tower).await.unwrap().unwrap();
            jobs::schedule(tx, &tower).await.unwrap();
            let pending = jobs::Deadline::of(&tower).unwrap().id();
            let stacks = load_items(tx, &sde, ItemQuery::Location(id)).await.unwrap();
            let stack = |ty| stacks.iter().find(|i| i.type_id == ty).unwrap();
            let papers = stack(charter);
            let blocks = stack(block);
            let stront = stack(reinforcement::STRONTIUM);
            let wrong_bay = transfers::insert(tx, block, corp, id, SECONDARY, 51).await.unwrap();
            let child = creation::positioned(tx, 17187, corp, tower.system_id, tower.position).await.unwrap();
            let module = one(tx, &sde, child).await.unwrap();
            store::facilities::insert(tx, &module, tower.position).await.unwrap();
            let mut f = store::facilities::get(tx, child, true).await.unwrap().unwrap();
            f.tower_id = Some(id);
            f.phase = "online".into();
            store::facilities::save(tx, &f).await.unwrap().unwrap();
            let cargo = transfers::insert(tx, block, corp, child, 0, 87).await.unwrap();
            let hit = TowerHit { item_id: id, version: tower.version, before: [0.8, 1.0, 1.0],
                after: [0.0, 0.0, -0.01], aggressor: 0, corp: 0, alliance: None, ship: None, weapon: None };
            let probability = crate::lua::content_policy("ship_loss").unwrap().ship_loss().unwrap().drop_probability();
            let remaining = blocks.quantity - cost;
            let seed = (0..1024).find(|&seed| dropped_units(seed, blocks.item_id as u64, remaining, probability) > 0).unwrap();
            let projection = reinforcement::hit_in(tx, out, &sde, hit, seed, now).await.unwrap();
            assert!(projection.view.is_none());
            let root = projection.debris.unwrap();
            let orphan = &projection.children[0];
            assert_eq!((orphan.item_id, orphan.tower_id, orphan.phase.as_str()), (child, None, "anchored"));
            assert_eq!(one(tx, &sde, cargo).await.unwrap().location_id, child);
            assert!(store::get(tx, id, false).await.unwrap().is_none());
            assert!(dao::jobs::lock_job(tx, &pending).await.unwrap().is_none());
            assert!(load_items(tx, &sde, ItemQuery::Id(id)).await.unwrap().is_empty());
            let home = dao::corporations::registry::headquarters(tx, corp).await.unwrap().unwrap().station_id.unwrap();
            for (item, qty) in [(papers.item_id, papers.quantity - 1), (wrong_bay, 51)] {
                let returned = one(tx, &sde, item).await.unwrap();
                assert_eq!((returned.location_id, returned.flag_id, returned.owner_id, returned.quantity),
                    (home, FLAG_HANGAR, corp, qty));
            }
            let replay = reinforcement::hit_in(tx, out, &sde, hit, seed, now).await.unwrap();
            assert!(replay.debris.is_none() && replay.children.is_empty());
            assert_eq!(store::testing::terminal_alerts(tx, pilot, corp).await.unwrap(), before + 1);
            let report = store::testing::terminal_report(tx, &tower).await.unwrap();
            let meta = persistent_debris::get(tx, root).await.unwrap().unwrap();
            assert_eq!(meta.killmail_id, Some(report.kill));
            let can = one(tx, &sde, root).await.unwrap();
            assert_eq!((can.type_id, can.owner_id, can.location_id), (TYPE_CARGO_CONTAINER, corp, tower.system_id));
            let contents = load_items(tx, &sde, ItemQuery::Location(root)).await.unwrap();
            assert_eq!(report.blob.matches("<i ").count(), 2);
            for (item, quantity) in [(blocks, remaining), (stront, stront.quantity)] {
                let dropped = dropped_units(seed, item.item_id as u64, quantity, probability);
                let actual: i64 = contents.iter().filter(|i| i.type_id == item.type_id).map(|i| i.quantity).sum();
                assert_eq!(actual, dropped);
                assert!(report.blob.contains(&format!("<i t={} f={} s=0 d={} x={} />",
                    item.type_id, item.flag_id, dropped, quantity - dropped)));
            }
            Err::<(), CallError>(invalid())
        })
    }, |(), _: Outbox| async { panic!("rolled-back loss must not dispatch") }).await;
    assert!(matches!(result, Err(CallError::User { .. })));
    assert_eq!(store::get(db, id, false).await.unwrap().unwrap().version, row.version);
    assert_eq!(store::testing::terminal_alerts(db, pilot, row.corp_id).await.unwrap(), before);
    assert!(!dao::killmails::victim_exists(db, id).await.unwrap());
}
