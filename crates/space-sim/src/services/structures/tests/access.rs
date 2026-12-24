//! Capture only dispatched replies and events received by an online manager.
use super::{Client, Value, rpc};
use infinity_core::session::OnlineSession;
use infinity_storage::dao::structures::bindings::AffectedStructure;
use marshal::Value::{Bool, Int, List};

pub(super) async fn save_and_notify(c: &mut Client, manager: i64, id: i64, data: Value) {
    let structure = 1;
    let system = 30000142;
    let mut session = OnlineSession::from_session(&c.session).unwrap();
    session.character_id = manager;
    session.corporation_role = super::ROLE_STATION_MANAGER;
    session.station_id = Some(structure);
    session.system_id = Some(system);
    let (tx, mut events) = tokio::sync::mpsc::unbounded_channel();
    c.world.register_pilot(manager, tx);
    c.world.set_online_session(manager, Some(session));
    rpc(c, "SaveProfileSettings", &[Int(id), data], None).await.unwrap();
    let (event, args) = events.try_recv().unwrap();
    assert_eq!(event, "OnProfileSettingsChange");
    assert_eq!(args, [List(vec![Int(id)])]);
    #[cfg(feature = "tests-content")]
    crate::services::tests::capture_notice(&event, &args);
    assert!(events.try_recv().is_err());

    // No instance SQL in this phase: exercise the publisher separately from Save.
    let affected = AffectedStructure { structure_id: structure, solar_system_id: system, profile_id: id };
    super::super::AccessChange::new(&[affected, affected], &[id].into()).publish(&c.world);
    for (name, expected) in [("OnStructureServiceChanged", vec![Int(structure)]),
        ("OnDockingAccessChangedForCurrentSolarSystem", vec![])] {
        let (event, args) = events.try_recv().unwrap();
        assert_eq!(event, name);
        assert_eq!(args, expected);
        #[cfg(feature = "tests-content")]
        crate::services::tests::capture_notice(&event, &args);
    }
    assert!(events.try_recv().is_err());
    c.world.unregister_pilot_generation(manager, None);

    for (method, key, expected) in [("CharacterHasSetting", 4, Bool(false)),
        ("CharacterHasService", 5, Bool(false)), ("CharacterGetService", 5, Value::None)] {
        assert_eq!(rpc(c, method, &[Int(structure), Int(key)], None).await.unwrap(), expected);
    }
    assert_eq!(rpc(c, "CharacterGetServices", &[Int(structure)], None).await.unwrap(), Value::Dict(vec![]));
    assert!(matches!(rpc(c, "CharacterCheckService", &[Int(structure), Int(5)], None).await,
        Err(infinity_service::call::CallError::User { msg, .. }) if msg == "StructureMarketDenied"));
}
