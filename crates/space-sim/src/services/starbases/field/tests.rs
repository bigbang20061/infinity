//! Assertions in the committed onlining transaction scenario.
use super::*;

pub(in crate::services::starbases) async fn committed(c: &Client, id: i64) {
    let row = store::get(&c.db, id, false).await.unwrap().unwrap();
    let view = snapshot(&row).unwrap();
    let field = view.field_id.unwrap();
    assert!(field > 0 && field != id);
    let (generation, verifier) = pos_mgr::verifier(&c.db, id).await.unwrap().unwrap();
    assert_eq!(generation, view.password_generation);
    assert!(tokio::task::spawn_blocking(move || verifier.matches("False")).await.unwrap());
    let radius = c.sde.starbases.deployable(row.type_id).unwrap().shield_radius;
    let ship = Identity::from_session(&c.session).ship_id.unwrap();
    c.world.with(row.system_id, move |s| {
        let sphere = s.ball(field).unwrap();
        assert_eq!(sphere.pos, row.position);
        assert_eq!(f64::from(sphere.radius), radius);
        assert_eq!(sphere.owner_id, row.corp_id);
        assert!(sphere.slim.contains(&("controlTowerID", Value::Int(id))));
        let harmonic = sphere.slim.iter().find(|(key, _)| *key == "harmonic").unwrap().1.clone();
        assert_eq!(harmonic, Value::Int(view.harmonic));
        super::super::acceptance::capture("FieldProjection", &Value::tuple([
            Value::Int(id), Value::Int(field), Value::Int(i64::from(sphere.type_id)),
            Value::Int(sphere.owner_id), Value::Float(f64::from(sphere.radius)), harmonic,
        ]));
        assert!(s.ball(id).unwrap().slim.contains(&("forceFieldID", Value::Int(field))));
        assert_eq!(s.inside_force_field_ball(field), Some(id));
        assert!(s.force_field_allows(ship, id));
        assert!(!s.force_field_allows(field, id));
        assert!(s.force_field_protected(field));
        assert!(!s.force_field_protected(id));
    }).await.unwrap();
}
