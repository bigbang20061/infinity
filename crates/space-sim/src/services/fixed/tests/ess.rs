use super::*;
use crate::services::{self}; use infinity_service::call::CallError;

const WRITES: [&str; 5] = ["AttemptLinkToMainBank", "AttemptLinkToReserveBank", "RequestMainBankUnlink", "RequestReserveBankUnlink", "RequestUnlockReserveBank"];



fn refusal(error: CallError, text: &str) {
    let CallError::User { msg, dict } = error else { panic!("expected UserError") };
    assert_eq!(msg, infinity_core::messages::MSG_CUSTOM_NOTIFY);
    assert_eq!(dict, vec![("notify".into(), Value::unicode(text))]);
    let encoded = infinity_service::values::user_error(&msg, dict);
    assert_eq!(marshal::loads(&marshal::dumps(&encoded)).unwrap(), encoded);
}



#[tokio::test]
#[ignore = "requires dedicated INFINITY_TEST_DATABASE_URL with SDE and external flock"]
async fn real_dispatch_refusals_preserve_owner_other_and_connection() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let owner = services::tests::fixture::create(&db).await.unwrap();
    let other = services::tests::fixture::create(&db).await.unwrap();
    let test_db = db.clone();
    let result = tokio::spawn(async move {
        // SDE essreservekeys keyTypeID fixture.
        let key_type = 57714;
        infinity_storage::dao::items::transfers::insert(&test_db, key_type, owner.character, owner.character, infinity_core::consts::FLAG_HANGAR, 3).await.unwrap();
        infinity_storage::dao::items::transfers::insert(&test_db, key_type, other.character, other.character, infinity_core::consts::FLAG_HANGAR, 3).await.unwrap();
        let (mut client, peer) = services::tests::client(test_db.clone(), owner.character).await;
        client.login.user_id = owner.account;
        let empty = Value::Dict(vec![]);
        let kwargs = Value::dict([("unexpected", Value::Bool(true))]);
        let valid_unlock_args = [Value::Int(i64::from(key_type))];
        let malformed_args = [Value::Int(i64::from(key_type)), Value::Int(other.character)];
        for role in [0, i64::MAX] {
            client.login.role = role;
            client.session.apply(vec![("role", Value::Int(role))]);
            for method in WRITES {
                let authentic_args: &[Value] = if method == "RequestUnlockReserveBank" { &valid_unlock_args } else { &[] };
                for (arguments, kw, bound) in [(authentic_args, &empty, false), (&malformed_args[..], &kwargs, true)] {
                    let before = (crate::dao::tests::structure_snapshot(&test_db, owner.character).await.unwrap(), crate::dao::tests::structure_snapshot(&test_db, other.character).await.unwrap());
                    let session: Vec<_> = client.session.attributes().map(|(k, v)| (k.to_owned(), v.clone())).collect();
                    let outbox = client.outbox.len();
                    let c = Call { request: None, service: "essMgr", method, args: arguments, kwargs: kw, bound, bind_params: None };
                    if !bound && method.ends_with("Unlink") {
                        assert_eq!(services::dispatch(&mut client, &c).await.unwrap(), Value::None);
                    } else {
                        refusal(services::dispatch(&mut client, &c).await.unwrap_err(), if bound {
                            infinity_core::messages::ess::INVALID_REQUEST
                        } else { infinity_core::messages::ess::UNAVAILABLE });
                    }
                    assert_eq!((crate::dao::tests::structure_snapshot(&test_db, owner.character).await.unwrap(), crate::dao::tests::structure_snapshot(&test_db, other.character).await.unwrap()), before);
                    assert_eq!(client.session.attributes().map(|(k, v)| (k.to_owned(), v.clone())).collect::<Vec<_>>(), session);
                    assert_eq!(client.outbox.len(), outbox);
                    let mut byte = [0];
                    assert_eq!(peer.try_read(&mut byte).unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
                }
            }
        }
    }).await;
    services::tests::fixture::cleanup(&db, owner).await.unwrap();
    services::tests::fixture::cleanup(&db, other).await.unwrap();
    result.unwrap();
}
