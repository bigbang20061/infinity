//! Live pilot corporation and alliance metadata in the actor-owned ballpark.
//! Destiny slim items use the current session affiliation; no persistent state is changed.
//! Slim changes use the system's ordered scene channel.
use super::*;

impl System {
    /// Loot containers keep birth identity even when their owner's law changes.
    pub(in crate::space) fn publish_law_faction(&mut self, item: i64, faction: Option<i64>) {
        let Some(ball) = self.ball(item) else { return };
        if self.sde().and_then(|sde| sde.types.get(ball.type_id)).and_then(|ty| ty.group_id)
            .is_some_and(|group| infinity_core::consts::CARGO_CONTAINER_GROUPS.contains(&group)) { return; }
        if ball.war_faction_id() == faction && ball.slim.iter().any(|(key, _)| *key == "warFactionID") { return; }
        let Some(ball) = self.balls.get_mut(&item) else { return };
        ball.set_war_faction_id(faction);
        let slim = ball.slim_item();
        self.publish_destiny(item, |stamp| vec![crate::space::event(stamp, "OnSlimItemChange", vec![marshal::Value::Int(item), slim])]);
    }

    pub(crate) fn prune_combat_character_scopes(&mut self) {
        let Some(facts) = self.combat_facts.as_mut() else { return };
        if facts.scope_cleanup_needed() {
            facts.prune_character_scopes(self.pilots.keys().copied());
        }
    }

    pub(crate) fn refresh_pilot_affiliation(&mut self, character: i64, ship: i64, corp: Option<i64>, alliance: Option<i64>) {
        if self.pilots.get(&character).map(|p| p.ship_id) != Some(ship) { return; }
        let corp = corp.unwrap_or(-1);
        let alliance = alliance.unwrap_or(-1);
        let Some(ball) = self.balls.get(&ship) else { return };
        if ball.corp_id == corp && ball.alliance_id == alliance { return; }
        self.close_combat_character_boundary(character).expect("combat affiliation boundary invariant");
        let Some(ball) = self.balls.get_mut(&ship) else { return };
        ball.corp_id = corp;
        ball.alliance_id = alliance;
        let slim = ball.slim_item();
        self.rebind_combat_character(character, (corp > 0).then_some(corp), (alliance > 0).then_some(alliance));
        self.refresh_force_field(ship);
        self.publish_destiny(ship, |stamp| vec![event(stamp, "OnSlimItemChange", vec![Value::Int(ship), slim])]);
    }
}

impl crate::space::World {
    /// Queue one committed owner-affiliation change on running scenes only.
    pub(crate) fn publish_war_faction(&self, owner: i64, faction: Option<i64>, corporation: bool) {
        for (system, _) in self.running_handles() {
            self.post(system, move |s| {
                if corporation { s.refresh_corporation_war_faction(owner, faction); }
                else { s.refresh_character_war_faction(owner, faction); }
            });
        }
    }
}

#[cfg(all(test, feature = "tests-space"))]
mod tests;
