use super::*;
use prost_reflect::ReflectMessage;

fn decode_content_text(kind: Message, text: &str) -> anyhow::Result<DynamicMessage> {
    Ok(DynamicMessage::parse_text_format(descriptor(kind)?, text)?)
}

#[test]
fn descriptor_and_zero_chip_text_round_trip() {
    validate().unwrap();
    let chips = [Chip { type_id: 1, quantity: 0 }, Chip { type_id: 2, quantity: 1 }];
    let text = encode_content_text(Response::User { identity: Identity { user: 1, character: 2 }, chips: &chips }).unwrap();
    let decoded = decode_content_text(Message::User, &text).unwrap();
    let values = decoded.get_field_by_name("chips").unwrap();
    let Value::List(values) = values.as_ref() else { panic!("chips must be repeated") };
    assert_eq!(values.len(), 2);
    let Value::Message(first) = &values[0] else { panic!("chip must be a message") };
    assert_eq!(first.get_field_by_name("quantity").unwrap().as_ref(), &Value::U32(0));
}

fn child(message: &DynamicMessage, name: &str) -> DynamicMessage {
    message.get_field_by_name(name).unwrap().as_message().unwrap().clone()
}
fn entries(message: &DynamicMessage, name: &str) -> Vec<DynamicMessage> {
    message.get_field_by_name(name).unwrap().as_list().unwrap().iter()
        .map(|value| value.as_message().unwrap().clone()).collect()
}
fn number(message: &DynamicMessage, name: &str) -> u32 {
    message.get_field_by_name(name).unwrap().as_u32().unwrap()
}
fn assert_compound(message: &DynamicMessage, node: u32) {
    assert_eq!(child(message, "user").get_field_by_name("sequential").unwrap().as_i32(), Some(1));
    assert_eq!(number(&child(message, "character"), "sequential"), 2);
    assert_eq!(number(&child(message, "node"), "sequential"), node);
}
fn identity() -> Identity { Identity { user: 1, character: 2 } }

#[test]
fn tree_delta_preserves_node_order_and_consumed_balances() {
    let nodes = [Node { node: 9, level: 2 }, Node { node: 3, level: 0 }];
    let consumed = [ConsumedChip { type_id: 5, consumed_quantity: 7, last_quantity: 11 }];
    let text = encode_content_text(Response::Tree { identity: identity(), tree: 4, nodes: &nodes, consumed: &consumed }).unwrap();
    let tree = decode_content_text(Message::Tree, &text).unwrap();
    assert_eq!(number(&child(&tree, "tree"), "sequential"), 4);
    let decoded = entries(&tree, "unlock_nodes");
    assert_eq!(decoded.len(), 2);
    for (entry, expected) in decoded.iter().zip(&nodes) {
        assert_compound(&child(entry, "id"), expected.node);
        assert_eq!(number(&child(entry, "attributes"), "level"), expected.level);
    }
    let chips = entries(&tree, "consumed_chips");
    assert_eq!(chips.len(), 1);
    assert_eq!(child(&chips[0], "type").get_field_by_name("sequential").unwrap().as_u64(), Some(5));
    assert_eq!(number(&chips[0], "consumed_quantity"), 7);
    assert_eq!(number(&chips[0], "last_quantity"), 11);
    let exchange = encode_content_text(Response::Exchange { identity: identity(), corporation: 3 }).unwrap();
    let exchange = decode_content_text(Message::Exchange, &exchange).unwrap();
    assert_eq!(number(&child(&exchange, "corporation"), "sequential"), 3);
    assert!(exchange.descriptor().get_field_by_name("amount").is_none());
    assert!(encode_content_text(Response::Tree { identity: Identity { user: i64::from(i32::MAX) + 1, character: 2 }, tree: 4, nodes: &nodes, consumed: &[] }).is_err());
    assert!(encode_content_text(Response::Exchange { identity: identity(), corporation: i64::from(u32::MAX) + 1 }).is_err());
}

#[test]
fn mission_status_presence_active_identity_and_progress_round_trip() {
    let missions = [
        Mission { node: 9, status: MissionStatus::Progress(0) },
        Mission { node: 3, status: MissionStatus::Unlocked },
        Mission { node: 6, status: MissionStatus::Progress(12) },
    ];
    let text = encode_content_text(Response::Mission { identity: identity(), missions: &missions, active: Some(9) }).unwrap();
    let message = decode_content_text(Message::Mission, &text).unwrap();
    assert_compound(&child(&message, "active_mission"), 9);
    let decoded = entries(&message, "missions");
    assert_eq!(decoded.len(), missions.len());
    for (entry, expected) in decoded.iter().zip(&missions) {
        assert_compound(&child(entry, "id"), expected.node);
        let attributes = child(entry, "attributes");
        match expected.status {
            MissionStatus::Unlocked => {
                assert!(attributes.has_field_by_name("unlocked"));
                assert_eq!(attributes.get_field_by_name("unlocked").unwrap().as_bool(), Some(true));
                assert!(!attributes.has_field_by_name("mission_process"));
            }
            MissionStatus::Progress(progress) => {
                assert!(attributes.has_field_by_name("mission_process"));
                assert_eq!(number(&attributes, "mission_process"), progress);
                assert!(!attributes.has_field_by_name("unlocked"));
            }
        }
    }
    let inactive = encode_content_text(Response::Mission { identity: identity(), missions: &missions, active: None }).unwrap();
    assert!(!decode_content_text(Message::Mission, &inactive).unwrap().has_field_by_name("active_mission"));
    let progress = encode_content_text(Response::Progress { identity: identity(), node: 9, added: 5, last_progress: 12 }).unwrap();
    let progress = decode_content_text(Message::Progress, &progress).unwrap();
    assert_compound(&child(&progress, "mission"), 9);
    assert_eq!(number(&progress, "added"), 5);
    assert_eq!(number(&progress, "last_progress"), 12);
    let active = encode_content_text(Response::Active { identity: identity(), node: 6 }).unwrap();
    assert_compound(&child(&decode_content_text(Message::Active, &active).unwrap(), "mission"), 6);
}
