//! Real LP balance mutations with a recording effect sink, not a replacement authority.
//! The runtime fixture cannot be imported by this lower crate; local rows are rolled
//! back with the native transaction. No schema or production fixture is duplicated.
use super::*;
use marshal::Value;

#[derive(Default)]
struct Effects {
    earned: Vec<(i64, i64, i64, LoyaltyReason, i64, FactContext)>,
    notices: Vec<(i64, String, Vec<Value>)>,
}
impl Notifications for Effects {
    fn notify_client(&mut self, _: &str, _: Vec<Value>) { panic!("LP changes target owners"); }
    fn notify_pilot(&mut self, character: i64, event: &str, args: Vec<Value>) {
        self.notices.push((character, event.to_owned(), args));
    }
}
impl LoyaltyEvents for Effects {
    fn loyalty_points_earned(&mut self, character: i64, issuer: i64, amount: i64, reason: LoyaltyReason, at: i64, context: FactContext) {
        self.earned.push((character, issuer, amount, reason, at, context));
    }
}
fn mutation(reason: LoyaltyReason, origin: FactOrigin) -> LoyaltyMutation {
    LoyaltyMutation {
        reason, occurred_at: infinity_core::time::filetime_now(),
        context: FactContext { corporation_id: None, alliance_id: None, faction_id: None,
            ship_id: None, ship_type_id: None, system_id: None, station_id: None, origin },
    }
}
async fn connection() -> tokio_postgres::Client {
    let url = std::env::var("INFINITY_TEST_DATABASE_URL").expect("dedicated test database required");
    let (client, connection) = tokio_postgres::connect(&url, tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move { connection.await.unwrap(); });
    client
}
async fn character(tx: &tokio_postgres::Transaction<'_>) -> i64 {
    let id: i64 = tx.query_one("SELECT nextval('game.accounts_user_id_seq') AS id", &[]).await.unwrap().get("id");
    let account = infinity_storage::dao::accounts::authentication::register(tx, &format!("lp-earning-{id}"), b"fixture", 0, 0).await.unwrap();
    tx.query_one("INSERT INTO game.characters (user_id, name, race_id, bloodline_id, gender_id, corporation_id) VALUES ($1, $2, 1, 1, 1, 1) RETURNING character_id",
        &[&account.user_id, &format!("lp-earning-{id}")]).await.unwrap().get("character_id")
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn natural_fw_personal_credit_earns_exact_receipt_and_corporate_credit_does_not() {
    let mut client = connection().await;
    let tx = client.transaction().await.unwrap();
    let owner = character(&tx).await;
    let issuer = 1000180;
    let mut effects = Effects::default();
    let receipt = mutation(LoyaltyReason::FactionWarfare, FactOrigin::Natural);
    add_lp(&tx, &mut effects, owner, issuer, 90, receipt.clone()).await.unwrap();
    assert_eq!(lp_balance(&tx, owner, issuer).await.unwrap(), 90);
    assert_eq!(effects.earned.len(), 1);
    let earned = &effects.earned[0];
    assert_eq!((earned.0, earned.1, earned.2, earned.3, earned.4), (owner, issuer, 90, LoyaltyReason::FactionWarfare, receipt.occurred_at));
    assert_eq!(earned.5.corporation_id, Some(1));
    assert_eq!(effects.notices[0], (owner, "OnLPChange".to_owned(), vec![Value::str("lp"), Value::Int(issuer), Value::Int(0), Value::Int(90)]));
    // Settlement supplies the net personal credit above and the treasury leg separately.
    change_lp(&tx, &mut effects, 1, issuer, 10, true, receipt).await.unwrap();
    assert_eq!(effects.earned.len(), 1);
    assert_eq!(effects.notices.last().unwrap().1, "OnCorpLPChange");
    tx.rollback().await.unwrap();
}

#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL and external flock"]
async fn mission_earning_and_non_earning_adjustments_preserve_their_semantics() {
    let mut client = connection().await;
    let tx = client.transaction().await.unwrap();
    let owner = character(&tx).await;
    let issuer = 1000180;
    let mut effects = Effects::default();
    add_lp(&tx, &mut effects, owner, issuer, 10, mutation(LoyaltyReason::MissionReward, FactOrigin::Natural)).await.unwrap();
    assert_eq!(effects.earned.len(), 1);
    assert_eq!(effects.earned[0].3, LoyaltyReason::MissionReward);
    for (reason, origin, amount) in [
        (LoyaltyReason::FactionWarfare, FactOrigin::Qa, 10),
        (LoyaltyReason::MissionReward, FactOrigin::Qa, 10),
        (LoyaltyReason::ChipExchange, FactOrigin::Natural, 10),
        (LoyaltyReason::DailyReward, FactOrigin::Natural, 10),
        (LoyaltyReason::GmAdjustment, FactOrigin::Gm, 10),
        (LoyaltyReason::StorePurchase, FactOrigin::Natural, -1),
        (LoyaltyReason::DailyCompletion, FactOrigin::Natural, -1),
        (LoyaltyReason::FactionWarfare, FactOrigin::Natural, -1),
        (LoyaltyReason::FactionWarfare, FactOrigin::Natural, 0),
    ] {
        add_lp(&tx, &mut effects, owner, issuer, amount, mutation(reason, origin)).await.unwrap();
    }
    add_lp(&tx, &mut effects, owner, infinity_core::consts::CORP_HERALDRY, 10, mutation(LoyaltyReason::FactionWarfare, FactOrigin::Natural)).await.unwrap();
    assert_eq!(effects.earned.len(), 1);
    assert_eq!(lp_balance(&tx, owner, issuer).await.unwrap(), 57);
    tx.rollback().await.unwrap();
}
