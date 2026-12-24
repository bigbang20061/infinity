//! Capture the deployed corporation's actual broker responses on both orbitals.
use super::Fixture;
use crate::services::{self, tests};
use infinity_service::call::Call;
use marshal::Value::{Int, None as Null};

pub(super) async fn settings(f: &Fixture, pilot: usize, item: i64) {
    let r = &f.resources;
    let (mut client, _peer) = tests::client_with_sde(
        r.db.clone(), f.ids.characters[pilot], r.sde.clone()).await;
    client.world = r.world.clone();
    client.login.user_id = f.ids.account;
    let system = Int(f.ids.systems[0]);
    client.session.apply(vec![("userid", Int(f.ids.account)), ("shipid", Int(f.ids.ships[pilot])),
        ("corpid", Int(f.ids.corps[pilot])), ("solarsystemid", system.clone()), ("solarsystemid2", system.clone())]);
    let call = Call { request: None, service: "planetOrbitalRegistryBroker", method: "GetSettingsInfo",
        args: &[Int(item)], kwargs: &Null, bound: true, bind_params: Some(&system) };
    let result = Box::pin(services::dispatch(&mut client, &call)).await;
    tests::capture_call(&call, &result);
    result.unwrap();
}
