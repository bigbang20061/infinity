//! Durable ship adaptation mission delivery through the shared progress registry.
//! The client consumes descriptor-driven mission notices, not journal records.
//! Matching uses immutable retained catalogue policy and historical producer hulls;
//! game.ship_adaption_* stores assignments, exact carry and target occurrences.
//! Only natural canonical facts count. Unpublished combat-site and mining-burst
//! missions remain validated catalogue records, never assignable tasks.

mod matching;
mod source;

use std::{collections::BTreeMap, future::Future, pin::Pin, sync::Arc};
use infinity_core::binary_amount::{accumulate_capped, ExactBinarySum};
use infinity_service::call::db_err;
use infinity_storage::{dao::{characters, ship_adaption::{self as dao, missions}}, transaction::TxFuture};
use crate::{db::{Transaction, outbox::Outbox}, lua::content::protocol::{self, Identity, Response}};
use super::{ApplyError, ContentProgressResources, DeliveryKey, DeliveryMode, DurableRegistration, EventEnvelope, PrepareOutcome, PreparedDelivery};


pub fn registration() -> DurableRegistration {
    DurableRegistration {
        consumer_key: "ship_adaption.missions",
        kinds: &["NpcDestroyed", "PlayerKillCredited", "CombatActionsApplied", "StargateJumped", "WormholeEntered", "ExplorationSiteCompleted", "MissionCompleted"],
        mode: DeliveryMode::Prepared(prepare),
    }
}

struct Credit { at: i64, ordinal: i64, amount: infinity_core::binary_amount::BinaryAmount, target: Option<missions::UniqueTarget> }
struct TaskPlan { index: usize, maximum: i64, credits: Vec<Credit> }
struct CharacterPlan { character: i64, user: i64, expected: dao::FullSnapshot, tasks: Vec<TaskPlan> }
struct Delivery { key: DeliveryKey, event: EventEnvelope, characters: Vec<CharacterPlan> }

fn prepare(resources: ContentProgressResources, key: DeliveryKey) -> Pin<Box<dyn Future<Output = Result<PrepareOutcome, ApplyError>> + Send>> {
    Box::pin(async move {
        let event = match crate::dao::progress::delivery(&resources.db, &key).await? {
            crate::dao::progress::DeliveryState::Applied => return Ok(PrepareOutcome::AlreadyApplied),
            crate::dao::progress::DeliveryState::Terminal => return Err(ApplyError::Terminal),
            crate::dao::progress::DeliveryState::Missing => return Err(db_err(anyhow::anyhow!("adaptation delivery missing")).into()),
            crate::dao::progress::DeliveryState::Pending(event) => event,
        };
        let facts = source::facts(&event, &resources.sde).map_err(ApplyError::Permanent)?;
        let mut by_character = BTreeMap::<i64, Vec<&source::Fact>>::new();
        for fact in &facts { by_character.entry(fact.character).or_default().push(fact); }
        let mut characters = Vec::with_capacity(by_character.len());
        for (character, facts) in by_character {
            let expected = dao::full_snapshot(&resources.db, character).await?;
            let user = characters::persistence::user_for_character(&resources.db, character).await?
                .ok_or_else(|| db_err(anyhow::anyhow!("adaptation event character missing")))?;
            let Some(subject) = expected.ledger.subject.as_ref() else {
                characters.push(CharacterPlan { character, user, expected, tasks: Vec::new() });
                continue;
            };
            // Resolving immutable definitions never invokes Lua and never falls back
            // to today's package when a historical task names an older version.
            resources.policies.catalogue.adaption(&subject.content_namespace, &subject.content_version)?;
            let mut tasks = Vec::new();
            for (index, task) in expected.tasks.iter().enumerate() {
                if task.completed { continue; }
                let task_definitions = resources.policies.catalogue.adaption(&subject.content_namespace, &task.content_version)?;
                let node = u32::try_from(task.node_id).map_err(db_err)?;
                let purchase = task_definitions.purchase(node).ok_or_else(|| db_err(anyhow::anyhow!("persisted adaptation task is not published")))?;
                if purchase.unlock != crate::lua::content::adaption::raw::Unlock::Mission {
                    return Err(db_err(anyhow::anyhow!("persisted adaptation task is not a mission")).into());
                }
                let node_definition = task_definitions.node(node).ok_or_else(|| db_err(anyhow::anyhow!("adaptation task node missing")))?;
                let mission = node_definition.unlock_mission_condition.as_ref().ok_or_else(|| db_err(anyhow::anyhow!("adaptation task conditions missing")))?;
                if task.progress >= mission.max_progress { continue; }
                let mut credits = Vec::new();
                let mut credited_sites = std::collections::BTreeSet::new();
                for fact in &facts {
                    if fact.family == matching::Family::Npc
                        && !fact.npc_type.is_some_and(|type_id| task_definitions.npc_ship_type(&resources.sde, type_id)) { continue; }
                    if !expected.intervals.iter().any(|interval| interval.node_id == task.node_id && interval.generation == task.generation
                        && interval.started_at <= fact.at && interval.ended_at.is_none_or(|end| fact.at < end)
                        && fact.contribution_at.is_none_or(|at| interval.started_at <= at && interval.ended_at.is_none_or(|end| at < end))) { continue; }
                    if matching::matches(mission, fact) && fact.site.is_none_or(|site| credited_sites.insert(site)) {
                        credits.push(Credit { at: fact.at, ordinal: fact.ordinal, amount: fact.amount.clone(), target: matching::unique(mission, fact) });
                    }
                }
                if !credits.is_empty() { tasks.push(TaskPlan { index, maximum: mission.max_progress, credits }); }
            }
            // Include nonmatches in the fence: a concurrent assignment may make
            // this very event eligible and must cause repreparation, not ack/drop.
            characters.push(CharacterPlan { character, user, expected, tasks });
        }
        Ok(PrepareOutcome::Ready(Arc::new(Delivery { key, event, characters })))
    })
}

impl PreparedDelivery for Delivery {
    fn key(&self) -> &DeliveryKey { &self.key }
    fn prelock<'a, 'tx>(&'a self, tx: &'a Transaction<'tx>) -> TxFuture<'a, (), ApplyError> {
        Box::pin(async move {
            for plan in &self.characters { characters::selection::lock_character(tx, plan.character).await?; }
            for plan in &self.characters {
                if let Some(subject) = &plan.expected.ledger.subject {
                    dao::lock_subject(tx, plan.character, &subject.content_version).await?;
                }
                if dao::full_snapshot(tx, plan.character).await? != plan.expected { return Err(ApplyError::Reprepare); }
            }
            Ok(())
        })
    }
    fn apply<'a, 'tx>(&'a self, tx: &'a Transaction<'tx>, outbox: &'a mut Outbox, _: &'a infinity_sde::Sde, event: &'a EventEnvelope) -> TxFuture<'a, (), ApplyError> {
        Box::pin(async move {
            if event != &self.event { return Err(ApplyError::Reprepare); }
            for plan in &self.characters {
                let mut changed = false;
                let mut displayed = false;
                for task_plan in &plan.tasks {
                    let task = &plan.expected.tasks[task_plan.index];
                    let mut sum = ExactBinarySum::default();
                    for credit in &task_plan.credits {
                        if let Some(target) = credit.target {
                            // Target-unique families count one accepted outcome each.
                            // Do not retain extra representatives after reaching Ready.
                            if sum.occurrences() >= u64::try_from(task_plan.maximum - task.progress).map_err(db_err)? { break; }
                            if !missions::accept_unique(tx, plan.character, task.node_id, task.generation, target,
                                credit.at, &event.source_namespace, &event.source_key, credit.ordinal).await? { continue; }
                        }
                        sum.add_amount(&credit.amount).map_err(db_err)?;
                    }
                    if sum.occurrences() == 0 { continue; }
                    let (added, carry) = accumulate_capped(&task.carry, &sum.to_amount(), u64::try_from(task_plan.maximum - task.progress).map_err(db_err)?).map_err(db_err)?;
                    let progress = task.progress + i64::try_from(added).map_err(db_err)?;
                    if !missions::save_progress(tx, plan.character, task, progress, &carry, task_plan.maximum, event.recorded_at).await? { return Err(ApplyError::Reprepare); }
                    changed = true;
                    if added != 0 {
                        displayed = true;
                        let text = protocol::encode_content_text(Response::Progress { identity: Identity { user: plan.user, character: plan.character },
                            node: u32::try_from(task.node_id).map_err(db_err)?, added: u32::try_from(added).map_err(db_err)?, last_progress: u32::try_from(progress).map_err(db_err)? }).map_err(db_err)?;
                        outbox.notify_pilot(plan.character, "OnMissionProgressAdded", vec![marshal::Value::str(text)]);
                    }
                }
                if !changed { continue; }
                let subject = plan.expected.ledger.subject.as_ref().expect("prepared subject");
                if !dao::advance(tx, plan.character, subject.revision, &subject.content_version).await? { return Err(ApplyError::Reprepare); }
                if displayed {
                    let snapshot = dao::full_snapshot(tx, plan.character).await?;
                    let text = crate::services::ship_adaption::wire::missions(&snapshot, plan.user, plan.character)?;
                    outbox.notify_pilot(plan.character, "OnMissionResponsed", vec![marshal::Value::str(text)]);
                }
            }
            Ok(())
        })
    }
}

