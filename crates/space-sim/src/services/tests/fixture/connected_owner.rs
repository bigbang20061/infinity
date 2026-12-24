//! Original connected owner lifecycle for fleet travel regressions.
//! Uses the ordinary client socket/run registration and resident SDE ancestry;
//! no substitute request owner or production visibility changes are involved.
use std::sync::Arc;
use tokio::sync::oneshot;
use marshal::Value;
use infinity_core::session::OnlineSession;
use infinity_wire::conn::Conn;
use crate::{client::Client, space};
use super::ShipFixture;

pub(in crate::services) async fn connect(db: &crate::db::Db, sde: &Arc<infinity_sde::Sde>, world: &Arc<space::World>, f: &ShipFixture, system: i64) -> (Client, Conn) {
    let row = sde.map.system(system).unwrap();
    let (constellation, region) = (row.constellation_id.unwrap(), row.region_id.unwrap());
    infinity_storage::dao::characters::ship::location(db, f.character, system, constellation, region).await.unwrap();
    let login = crate::handshake::Login { user_id: f.account, user_name: "conduit".into(), role: 0,
        client_id: f.account, session_id: f.account, language_id: "EN".into() };
    let (_listener, peer, mut client) = crate::services::tests::connected_client(db.clone(), sde.clone(), world.clone(), Arc::new(infinity_config::Config::default()), login).await;
    client.session.apply(vec![("userid", Value::Int(f.account)), ("charid", Value::Int(f.character)), ("corpid", Value::Int(1)),
        ("shipid", Value::Int(f.ship)), ("solarsystemid", Value::Int(system)), ("solarsystemid2", Value::Int(system)),
        ("constellationid", Value::Int(constellation)), ("regionid", Value::Int(region))]);
    world.register_pilot(f.character, client.notify_tx.clone());
    world.set_online_session(f.character, OnlineSession::from_session(&client.session));
    let addr = peer.peer_addr().unwrap();
    (client, Conn::new(peer, addr))
}
pub(in crate::services) async fn start(client: Client) -> (oneshot::Sender<()>, oneshot::Receiver<()>, tokio::task::JoinHandle<anyhow::Result<()>>) {
    let account = client.login.user_id;
    let mut registration = crate::live_sessions::register(account, false).unwrap();
    registration.wait_for_predecessor().await;
    let mut caller = registration.caller_guard();
    let mut completed = registration.failure_target(&caller);
    caller.disarm();
    let run = client.run(registration);
    let (cancel, cancelled) = oneshot::channel();
    let (dropped, dropped_receipt) = oneshot::channel();
    let task = tokio::spawn(async move {
        let mut run = Box::pin(run);
        tokio::select! {
            result = &mut run => result,
            _ = cancelled => {
                drop(run);
                let _ = dropped.send(());
                let (leave, _) = completed.completed().await.expect("original cleanup owner lost");
                assert!(leave, "cleanup must checkpoint the original Client at its final location");
                Ok(())
            }
        }
    });
    (cancel, dropped_receipt, task)
}
