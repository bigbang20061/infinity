//! facWarMgr organization, rank and statistics protocol adapter.
//! Mirrors facWarSvc.py/dashboard; rules and persisted counters belong to infinity-social.
//! Legacy NPC militia employment and hub donations remain unavailable.
use crate::{client::Client, db::outbox::{Outbox, dispatch_world}};
use infinity_service::{call::{Call, CallResult, db_err, notify_error}, values::keyval};
use infinity_social::facwar::{membership, organizations::{self, OwnerKind, Action}, ranks};
use infinity_storage::dao::facwar::statistics;
use infinity_core::{consts::{GROUP_CHARACTER, GROUP_CORPORATION, GROUP_ALLIANCE}, time::filetime_now, messages::faction_warfare as text};
use marshal::Value;
fn optional(id: Option<i64>) -> Value { id.map(Value::Int).unwrap_or(Value::None) }
fn counters(s: statistics::Statistics) -> Value {
    Value::Dict([("killsY",s.kills_y),("killsLW",s.kills_lw),("killsTotal",s.kills_total),("vpY",s.vp_y),("vpLW",s.vp_lw),("vpTotal",s.vp_total)].into_iter().map(|(k,v)| (Value::str(k),Value::Int(v))).collect())
}
fn org_action(method: &str) -> Option<(OwnerKind, Action)> {
    Some(match method {
        "JoinFactionAsCorporation" => (OwnerKind::Corporation,Action::Join), "LeaveFactionAsCorporation" => (OwnerKind::Corporation,Action::Leave),
        "WithdrawJoinFactionAsCorporation" => (OwnerKind::Corporation,Action::WithdrawJoin), "WithdrawLeaveFactionAsCorporation" => (OwnerKind::Corporation,Action::WithdrawLeave),
        "JoinFactionAsAlliance" => (OwnerKind::Alliance,Action::Join), "LeaveFactionAsAlliance" => (OwnerKind::Alliance,Action::Leave),
        "WithdrawJoinFactionAsAlliance" => (OwnerKind::Alliance,Action::WithdrawJoin), "WithdrawLeaveFactionAsAlliance" => (OwnerKind::Alliance,Action::WithdrawLeave), _ => return None,
    })
}
pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    if call.service != "facWarMgr" { return None; }
    let action = org_action(call.method);
    if action.is_none() && !matches!(call.method, "JoinFactionAsCharacter" | "GetCorpFactionalWarStatus" | "GetCorporationWarFactionID" | "GetAllianceWarFactionID" | "GetFactionMilitiaCorporation" | "GetFactionCorporations" | "GetCharacterEnrolledFaction" | "GetMyCharacterRankOverview" | "GetMyCharacterRankInfo" | "GetCharacterRankInfo" | "CheckForRankChange" | "GetStats_Character" | "GetStats_Corp" | "GetStats_Alliance" | "GetStats_TopAndAllKillsAndVPs" | "GetSolarSystemLPs" | "DonateLPsToSolarSystem") { return None; }
    Some(async {
        let me = c.session.int("charid").filter(|id| *id > 0).ok_or_else(|| notify_error(text::INVALID_REQUEST))?;
        if !matches!(call.method, "JoinFactionAsCharacter" | "DonateLPsToSolarSystem") {
            let takes_id = action.is_some() || matches!(call.method, "GetCorporationWarFactionID" | "GetAllianceWarFactionID" | "GetFactionMilitiaCorporation" | "GetFactionCorporations" | "GetCharacterEnrolledFaction" | "GetCharacterRankInfo" | "GetSolarSystemLPs");
            if call.args.len() != usize::from(takes_id) || (!matches!(call.kwargs, Value::None) && !matches!(call.kwargs, Value::Dict(entries) if entries.is_empty())) {
                return Err(notify_error(text::INVALID_REQUEST));
            }
        }
        let now = filetime_now();
        let arg = || call.args.first().and_then(Value::as_int).ok_or_else(|| notify_error(text::INVALID_REQUEST));
        if let Some((kind, action)) = action {
            let faction = arg()?;
            let pin = crate::lua::content_policy("corporation_standings")?;
            let admission = crate::lua::admit_content(&pin)?;
            let policy = admission.policy().corporation_standings().cloned().ok_or_else(|| db_err(anyhow::anyhow!("invalid corporation standings policy")))?;
            let sde = c.sde.clone();
            let _law = super::super::crimewatch::law::fence(&c.world).write_owned().await;
            return c.db.transaction(|tx, outbox: &mut Outbox| { let sde = sde.clone(); let policy = policy.clone(); Box::pin(async move {
                organizations::change_in(tx, outbox, &sde, &policy, me, kind, faction, action, now).await?;
                Ok(Value::None)
            }) }, |v, outbox| std::future::ready({ crate::scheduler::wake(); dispatch_world(v, outbox, &c.world) })).await;
        }
        Ok(match call.method {
            "JoinFactionAsCharacter" => return Err(notify_error(text::UNAVAILABLE)),
            "DonateLPsToSolarSystem" => return Err(notify_error(text::DONATIONS_UNAVAILABLE)),
            "GetCharacterEnrolledFaction" => optional(membership::resolve_in(&c.db, arg()?).await?.faction_id),
            "GetCorpFactionalWarStatus" => {
                let row = organizations::status_in(&c.db, c.session.int("corpid").unwrap_or(0)).await?;
                keyval(vec![("status", optional(row.as_ref().map(|r| r.status))), ("factionID", optional(row.as_ref().map(|r| r.faction_id))), ("startDate", optional(row.as_ref().map(|r| r.start_date)))])
            },
            "GetCorporationWarFactionID" => {
                let corp = arg()?;
                optional(match c.sde.facwar.faction_for_militia_corporation(corp) { Some(f) => Some(f), None => organizations::effective_faction_in(&c.db, corp).await? })
            },
            "GetAllianceWarFactionID" => optional(organizations::effective_alliance_faction_in(&c.db, arg()?).await?),
            "GetFactionMilitiaCorporation" => optional(c.sde.facwar.militia_corporation(arg()?)),
            "GetFactionCorporations" => {
                let faction = arg()?;
                let militia = c.sde.facwar.militia_corporation(faction).ok_or_else(|| notify_error(text::INVALID_FACTION))?;
                let mut corporations = infinity_storage::dao::facwar::organizations::faction_corporations(&c.db, faction).await.map_err(db_err)?;
                corporations.push(militia);
                corporations.sort_unstable();
                corporations.dedup();
                Value::list(corporations.into_iter().map(Value::Int))
            },
            "GetSolarSystemLPs" => optional(infinity_storage::dao::facwar::systems::get(&c.db, arg()?).await.map_err(db_err)?.map(|r| r.system_lp)),
            "GetMyCharacterRankOverview" | "GetMyCharacterRankInfo" | "GetCharacterRankInfo" | "CheckForRankChange" => {
                let character = if call.method == "GetCharacterRankInfo" { arg()? } else { me };
                let faction = membership::resolve_in(&c.db, character).await?.faction_id;
                let rows = c.db.transaction(|tx, _: &mut Outbox| { let sde = c.sde.clone(); Box::pin(async move { ranks::refresh_in(tx, &sde, character, faction).await }) }, |rows, _| std::future::ready(Ok(rows))).await?;
                let rank_value = |r: &infinity_storage::dao::facwar::ranks::Rank| keyval(vec![("factionID",Value::Int(r.faction_id)),("currentRank",Value::Int(r.current_rank)),("highestRank",Value::Int(r.highest_rank))]);
                if call.method == "GetMyCharacterRankOverview" { Value::list(rows.iter().map(rank_value)) }
                else if call.method == "CheckForRankChange" { optional(rows.iter().find(|r| Some(r.faction_id) == faction).map(|r| r.current_rank)) }
                else { rows.iter().find(|r| Some(r.faction_id) == faction).map(rank_value).unwrap_or(Value::None) }
            },
            method => {
                let owners = [(GROUP_CHARACTER,statistics::CHARACTER,me),(GROUP_CORPORATION,statistics::CORPORATION,c.session.int("corpid").unwrap_or(0)),(GROUP_ALLIANCE,statistics::ALLIANCE,c.session.int("allianceid").unwrap_or(0))];
                if method == "GetStats_TopAndAllKillsAndVPs" {
                    let mut top = Vec::new();
                    let mut all = Vec::new();
                    for (group,kind,_) in owners {
                        let (t,a) = statistics::top_and_all(&c.db,kind,now).await.map_err(db_err)?;
                        top.push((Value::Int(group), counters(t)));
                        all.push((Value::Int(group), counters(a)));
                    }
                    Value::tuple([Value::Dict(top),Value::Dict(all)])
                } else {
                    let (_,kind,owner) = owners[match method { "GetStats_Character" => 0, "GetStats_Corp" => 1, _ => 2 }];
                    counters(statistics::read(&c.db,kind,owner,now).await.map_err(db_err)?)
                }
            }
        })
    }.await)
}
