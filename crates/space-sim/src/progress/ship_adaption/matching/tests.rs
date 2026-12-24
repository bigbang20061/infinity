use super::*;
use crate::lua::content::adaption::raw::Node;
use infinity_core::binary_amount::BinaryAmount;
use serde_json::json;

#[test]
fn mission_hull_predicates_do_not_use_passive_target_hulls() {
    for (family, selector, target) in [
        (Family::Player, SOURCE_HULL, tasks::VICTIM_UNIQUE_ALTERNATE),
        (Family::Jam, ECM_SOURCE_HULL, tasks::ECM_TARGET),
    ] {
        let node: Node = serde_json::from_value(json!({
            "node_type": 1, "unlock_type": 1, "target_ship_types": [1],
            "unlock_mission_condition": {
                "event_type": family as i64, "max_progress": 2, "mission_description": 1,
                "and_eq_conditions": [
                    {"condition_type": selector, "should_unique_in_period": 0, "value": 2},
                    {"condition_type": target, "should_unique_in_period": 1, "value": 0}
                ]
            }
        })).unwrap();
        let mission = node.unlock_mission_condition.as_ref().unwrap();
        tasks::validate_mission(mission).unwrap();
        let mut fact = Fact {
            character: 1, hull: 2, family, at: 1, ordinal: 0,
            amount: BinaryAmount { coefficient: "1".into(), exponent: 0 },
            destination: None, security_class: None, target_player: Some(2),
            mission_level: None, site: None, contribution_at: None, npc_type: None,
        };
        assert_eq!(node.target_ship_types.as_deref(), Some(&[1][..]));
        assert!(matches(mission, &fact));
        assert!(matches!(unique(mission, &fact), Some(UniqueTarget::Character(2))));
        // The passive hull does not satisfy a different mission source selector.
        fact.hull = 1;
        assert!(!matches(mission, &fact));
        fact.hull = 3;
        assert!(!matches(mission, &fact));
    }
}
