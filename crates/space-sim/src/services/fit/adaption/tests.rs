//! Real SDE attribute evaluation of hull-scoped passive nodes, not synthetic bonuses.
use super::*;
use crate::services::fit::{character::CharacterInputs, Fit};
use infinity_core::consts::{CATEGORY_SHIP, CATEGORY_SKILL, dogma::{ATTR_SKILL_LEVEL, ATTR_SKILL_POINTS}};
use infinity_dogma::{Key, EFFECT_CATEGORY_PASSIVE};
use infinity_storage::dao::skills::training::Skill;

#[tokio::test]
#[ignore = "requires a dedicated database with the retail SDE"]
async fn real_passive_attribute_uses_hull_scoped_max_without_permission_grant() {
    crate::tests::init_config();
    let db = crate::db::Db::connect(&crate::tests::database::test_database()).await.unwrap();
    let sde = Arc::new(crate::sde::load(&db).await.unwrap());
    let make = |hull, skill, level, adaption: Inputs| {
        let mut fit = Fit::for_space_type(sde.clone(), hull, vec![]);
        fit.dogma.ship_id = Some(1);
        fit.apply_character_inputs(&CharacterInputs { at: 1, adaption,
            trained: (level > 0).then_some(Skill { type_id: skill, level, skill_points: 0 }).into_iter().collect(),
            ..Default::default() });
        fit
    };
    // Find a real ship/skill/attribute combination whose passive effect changes
    // the evaluated output; no injected operand can make this check succeed.
    let mut found = None;
    'skills: for skill in sde.types.iter().filter(|ty| ty.category_id == Some(CATEGORY_SKILL)) {
        for effect in skill.effects().iter().filter_map(|entry| sde.dogma.effect(entry.effect_id))
            .filter(|effect| effect.effect_category.unwrap_or(0) == EFFECT_CATEGORY_PASSIVE) {
            for modifier in effect.modifiers().iter().filter(|m| m.domain == "shipID" && m.func == "ItemModifier") {
                for hull in sde.types.iter().filter(|ty| ty.category_id == Some(CATEGORY_SHIP)
                    && ty.fit_attribute(modifier.modified).is_some_and(|value| value > 0.0)) {
                    let low = make(hull.type_id, skill.type_id, 1, Inputs::default());
                    let high = make(hull.type_id, skill.type_id, 5, Inputs::default());
                    if low.dogma.value(Key::Ship, modifier.modified) != high.dogma.value(Key::Ship, modifier.modified) {
                        found = Some((hull.type_id, skill.type_id, modifier.modified, low, high));
                        break 'skills;
                    }
                }
            }
        }
    }
    let (hull, skill, attr, low, high) = found.expect("SDE must contain a level-scaled ship passive");
    let sources = |level| Inputs { revision: 1, sources: vec![Source { skill_type: skill, level, hulls: Arc::from([hull]) }] };
    let mut adapted = make(hull, skill, 1, sources(5));
    assert_eq!(adapted.dogma.value(Key::Ship, attr), high.dogma.value(Key::Ship, attr));
    assert_eq!(adapted.dogma.value(Key::Skill(skill), ATTR_SKILL_LEVEL), 1.0);
    assert_eq!(adapted.dogma.value(Key::Skill(skill), ATTR_SKILL_POINTS), low.dogma.value(Key::Skill(skill), ATTR_SKILL_POINTS));
    assert!(adapted.dogma.source_type(Key::Adaption(skill)).is_some());
    assert_eq!(crate::services::dogma::brain::compile(&adapted, 2, 1), crate::services::dogma::brain::compile(&high, 2, 1));
    let ordinary_wins = make(hull, skill, 5, sources(1));
    assert_eq!(ordinary_wins.dogma.value(Key::Ship, attr), high.dogma.value(Key::Ship, attr));
    assert!(ordinary_wins.dogma.source_type(Key::Adaption(skill)).is_none());
    let no_training = make(hull, skill, 0, sources(5));
    assert_eq!(no_training.dogma.value(Key::Ship, attr), high.dogma.value(Key::Ship, attr));
    assert!(no_training.dogma.source_type(Key::Skill(skill)).is_none());
    let other = sde.types.iter().find(|ty| ty.category_id == Some(CATEGORY_SHIP) && ty.type_id != hull).unwrap().type_id;
    let excluded = make(other, skill, 1, sources(5));
    assert!(excluded.dogma.source_type(Key::Adaption(skill)).is_none());
    // Character-only state retains purchases for later hull publications but
    // never publishes a hull-scoped passive source into the character brain.
    adapted.dogma.ship_id = None;
    adapted.apply_character_inputs(&CharacterInputs { at: 2, adaption: sources(5), ..Default::default() });
    assert!(adapted.dogma.source_type(Key::Adaption(skill)).is_none());
    assert_eq!(adapted.character_inputs().adaption.sources.len(), 1);
    // A stale ordinary character publish cannot discard a committed purchase.
    let mut retained = make(hull, skill, 1, sources(5));
    retained.apply_character_inputs(&CharacterInputs { at: 3, ..Default::default() });
    assert_eq!(retained.dogma.value(Key::Ship, attr), high.dogma.value(Key::Ship, attr));
    let mut unpiloted = Fit::for_space_type(sde, hull, vec![]);
    unpiloted.dogma.ship_id = Some(1);
    assert!(unpiloted.dogma.source_type(Key::Adaption(skill)).is_none());
}
