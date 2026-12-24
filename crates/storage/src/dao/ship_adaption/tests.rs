//! Real persistence flow for adaptation assignment, capped progress and unlock.
//! Requires a seeded character and a retained adaptation package; every write rolls back.

use super::*;

#[tokio::test]
#[ignore = "requires initialized dedicated INFINITY_TEST_DATABASE_URL, seeded character, retained adaptation package and external flock"]
async fn assignment_progress_and_unlock_preserve_other_task() {
    let url = std::env::var("INFINITY_TEST_DATABASE_URL").expect("dedicated test database URL");
    let (mut client, connection) = tokio_postgres::connect(&url, tokio_postgres::NoTls).await.unwrap();
    let driver = tokio::spawn(async move { connection.await.unwrap(); });
    let tx = client.transaction().await.unwrap();
    let character: i64 = tx.query_opt("SELECT character_id FROM game.characters c
        WHERE NOT EXISTS (SELECT 1 FROM game.ship_adaption_characters s WHERE s.character_id = c.character_id)
        ORDER BY character_id LIMIT 1 FOR UPDATE", &[]).await.unwrap()
        .expect("seed a character without adaptation state").get("character_id");
    let version: String = tx.query_opt("SELECT version FROM game.lua_content_versions WHERE namespace = 'ship_adaption' ORDER BY version LIMIT 1", &[])
        .await.unwrap().expect("seed a retained adaptation package").get("version");
    let mut at = infinity_core::time::filetime_now();
    let subject = lock_subject(&tx, character, &version).await.unwrap();
    assert_eq!(full_snapshot(&tx, character).await.unwrap().ledger.revision(), subject.revision);
    assert!(chips::credit(&tx, character, 1, 10).await.unwrap());
    assert!(missions::assign(&tx, character, 1, at).await.unwrap().unwrap().active);
    let first_start = at;
    at += 1;
    missions::assign(&tx, character, 1, at).await.unwrap().unwrap();
    let inactive = missions::ensure_inactive(&tx, character, 2, at).await.unwrap();
    assert_eq!((inactive.progress, inactive.generation, inactive.completed), (0, 1, false));
    assert_eq!(inactive.content_version, version);
    let assignments = full_snapshot(&tx, character).await.unwrap();
    assert!(assignments.missions[0].active);
    assert!(!assignments.missions[1].active);
    assert_eq!(missions::intervals(&tx, character).await.unwrap(), vec![
        missions::Interval { node_id: 1, generation: 1, started_at: first_start, ended_at: None },
    ]);
    let progress = missions::increment(&tx, character, 1, 3, 5, at).await.unwrap().unwrap();
    assert_eq!((progress.added, progress.mission.progress), (3, 3));
    let existing = missions::task(&tx, character, 1).await.unwrap().unwrap();
    assert_eq!(missions::ensure_inactive(&tx, character, 1, at).await.unwrap(), existing);
    at += 3 * infinity_core::consts::FILETIME_DAY;
    missions::assign(&tx, character, 2, at).await.unwrap().unwrap();
    assert!(missions::increment(&tx, character, 1, 1, 5, at).await.unwrap().is_none());
    let history = missions::intervals(&tx, character).await.unwrap();
    assert_eq!((history[0].started_at, history[0].ended_at), (first_start, Some(at)));
    let before = missions::task(&tx, character, 1).await.unwrap().unwrap();
    assert_eq!(before.content_version, version);
    let source_key = format!("assignment-{}-{first_start}", character);
    tx.execute("INSERT INTO game.progress_events
        (source_namespace, source_key, schema_version, kind, occurred_at, recorded_at, payload, context, origin, ordinal, subject_character_id)
        VALUES ('ship_adaption_test', $1, 1, 'fixture', $2, $2, '{}'::jsonb, '{}'::jsonb, 'Natural', 1, $3)",
        &[&source_key, &first_start, &character]).await.unwrap();
    let day = infinity_core::consts::FILETIME_DAY;
    let target = missions::UniqueTarget::System(1);
    assert!(missions::accept_unique(&tx, character, 1, 1, target, first_start + day, "ship_adaption_test", &source_key, 1).await.unwrap());
    assert!(!missions::accept_unique(&tx, character, 1, 1, target, first_start + 1, "ship_adaption_test", &source_key, 2).await.unwrap());
    assert!(missions::accept_unique(&tx, character, 1, 1, target, first_start, "ship_adaption_test", &source_key, 3).await.unwrap());
    assert!(missions::accept_unique(&tx, character, 1, 1, target, first_start + day + day, "ship_adaption_test", &source_key, 4).await.unwrap());
    let fraction = infinity_core::binary_amount::BinaryAmount::from_f64(0.75).unwrap();
    let (added, carry) = infinity_core::binary_amount::accumulate_capped(&before.carry, &fraction, 2).unwrap();
    assert_eq!(added, 0);
    assert!(missions::save_progress(&tx, character, &before, before.progress, &carry, 5, at).await.unwrap());
    let before = missions::task(&tx, character, 1).await.unwrap().unwrap();
    let (added, carry) = infinity_core::binary_amount::accumulate_capped(&before.carry, &fraction, 2).unwrap();
    assert_eq!(added, 1);
    assert!(missions::save_progress(&tx, character, &before, before.progress + 1, &carry, 5, at).await.unwrap());
    at += 1;
    assert_eq!(missions::assign(&tx, character, 1, at).await.unwrap().unwrap().progress, 4);
    let progress = missions::increment(&tx, character, 1, i64::MAX, 5, at).await.unwrap().unwrap();
    assert_eq!((progress.added, progress.mission.progress), (1, 5));
    assert!(missions::increment(&tx, character, 1, 1, 5, at).await.unwrap().is_none());
    at += 1;
    missions::assign(&tx, character, 2, at).await.unwrap().unwrap();
    assert!(missions::complete(&tx, character, 1, 5, at).await.unwrap());
    assert!(!missions::complete(&tx, character, 1, 5, at).await.unwrap());
    assert!(missions::assign(&tx, character, 1, at).await.unwrap().is_none());
    assert!(!nodes::upgrade(&tx, character, 1, 1, at).await.unwrap());
    assert!(nodes::upgrade(&tx, character, 1, 0, at).await.unwrap());
    assert!(!nodes::upgrade(&tx, character, 1, 0, at).await.unwrap());
    assert!(nodes::upgrade(&tx, character, 1, 1, at).await.unwrap());
    assert!(advance(&tx, character, subject.revision, &version).await.unwrap());
    let state = full_snapshot(&tx, character).await.unwrap();
    assert_eq!(state.ledger, snapshot(&tx, character).await.unwrap());
    assert_eq!(state.ledger.chips[0].balance, 10);
    assert_eq!(state.nodes, vec![nodes::Node { node_id: 1, level: 2, updated_at: at }]);
    assert_eq!(state.missions, vec![
        missions::Mission { node_id: 1, progress: 5, active: false, completed: true, updated_at: at },
        missions::Mission { node_id: 2, progress: 0, active: true, completed: false, updated_at: at },
    ]);
    assert_eq!(state.tasks.len(), 2);
    assert_eq!(state.tasks[0].generation, 1);
    assert!(state.tasks[0].completed);
    assert_eq!(state.intervals.iter().filter(|interval| interval.ended_at.is_none()).count(), 1);
    assert_eq!(state.intervals.iter().find(|interval| interval.ended_at.is_none()).unwrap().node_id, 2);
    tx.rollback().await.unwrap();
    drop(client);
    driver.await.unwrap();
}
