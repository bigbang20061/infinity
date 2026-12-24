//! Database fixtures for tower sovereignty, fuel notifications and teardown.
use crate::db::Db;

pub(crate) async fn claim(db: &Db, system: i64, corp: i64, alliance: i64, now: i64) {
    db.execute("INSERT INTO game.sov_systems(system_id,hub_item_id,claim_corporation_id,alliance_id,claim_time) VALUES ($1,nextval('game.items_item_id_seq'),$2,$3,$4)",
        &[&system, &corp, &alliance, &now]).await.unwrap();
}

pub(crate) async fn alerts(db: &Db, pilot: i64, corp: i64) -> Vec<String> {
    db.query("SELECT data FROM game.notifications WHERE receiver_id=$1 AND type_id=76 AND sender_id=$2 ORDER BY notification_id", &[&pilot, &corp])
        .await.unwrap().iter().map(|row| row.get("data")).collect()
}

pub(crate) async fn cleanup(db: &Db, system: i64, corp: i64, pilot: i64) {
    db.execute("DELETE FROM game.jobs j USING game.items i WHERE j.kind='starbase.deadline' AND split_part(j.job_id,':',2)=i.item_id::text AND i.owner_id IN ($1,$2)", &[&corp, &pilot]).await.unwrap();
    db.execute("DELETE FROM game.starbases WHERE corp_id=$1", &[&corp]).await.unwrap();
    db.execute("DELETE FROM game.notifications WHERE receiver_id=$1", &[&pilot]).await.unwrap();
    db.execute("DELETE FROM game.sov_systems WHERE system_id=$1 AND claim_corporation_id=$2", &[&system, &corp]).await.unwrap();
    db.execute("DELETE FROM game.alliances WHERE creator_corp_id=$1 AND creator_char_id=$2", &[&corp, &pilot]).await.unwrap();
}
