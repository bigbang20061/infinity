//! Public FW definitions, exact accepted matcher classes and external earned rights.
use super::*;
use super::super::{warfare, producers};
use infinity_storage::dao::projects;
use infinity_core::isk::IskAmount;

fn filtered(method: &str, system: i64, faction: i64, archetype: i64) -> DynamicMessage {
    let mut value = configuration(method);
    let parameters = [("solar_system","solarsystem",system),("faction","faction",faction),("complex_type","archetype",archetype)].into_iter().map(|(key,class,id)| {
        let mut parameter = crate::gateway::message::child(&value.descriptor(),"parameters").unwrap();
        put(&mut parameter,"key",P::String(key.into()));
        nested(&mut parameter,"matcher",|matcher| {
            let mut entry = crate::gateway::message::child(&matcher.descriptor(),"values").unwrap();
            put(&mut entry,"value_type",P::String(class.into()));
            put(&mut entry,"values",P::List(vec![P::String(id.to_string())]));
            put(matcher,"values",P::List(vec![P::Message(entry)]));
        });
        P::Message(parameter)
    }).collect();
    put(&mut value,"parameters",P::List(parameters));
    value
}

#[tokio::test]
#[ignore = "requires dedicated initialized SDE database, serialized Lua publication and external flock"]
async fn real_fw_freelance_archetype_owner_filters_external_drain_and_claim() {
    if !child("services::projects::tests::freelance::warfare::real_fw_freelance_archetype_owner_filters_external_drain_and_claim") {return;}
    let mut scene = Scene::warfare(true).await;
    let outcome = crate::tests::catch_scenario(async {
        let mut wrong = None;
        let mut captured_claims = Vec::new();
        for (index, method, defending) in [(0xa1,"CaptureFWComplex",false),(0xa2,"DefendFWComplex",true)] {
            let at = now();
            let site = warfare::site(&scene,at).await;
            let pin = crate::lua::content_policy("fw_complexes").unwrap();
            let archetype = pin.fw_complexes().unwrap().site(site.dungeon_id).unwrap().archetype;
            let mut authored = queries_participation::project(&scene,index,method,at);
            authored.target = 1;
            authored.configuration = filtered(method,site.system_id,site.owner_id,archetype);
            let create = authored.create(&scene,"fw-create");
            let reply = warfare::request(&scene,&create.request,0,at).await;
            let created = reply.get_field_by_name("created").unwrap();
            let id = warfare::identifier_text(created.as_message().unwrap(),"project");
            let uuid = crate::services::projects::model::uuid(&id).unwrap();
            let commit = project_request("Commit",Some(&uuid));
            warfare::request(&scene,&commit,3,at).await;
            if !defending {
                let attacker = *scene.gateway.world.sde().facwar.warzone(site.system_id).unwrap().factions.iter().find(|&&faction|faction!=site.owner_id).unwrap();
                let mut rejected_filter = queries_participation::project(&scene,0xa3,"participant-is-not-previous-owner",at);
                rejected_filter.target = 1;
                rejected_filter.configuration = filtered(method,site.system_id,attacker,archetype);
                let reply = warfare::request(&scene,&rejected_filter.create(&scene,"wrong-owner").request,0,at).await;
                let created = reply.get_field_by_name("created").unwrap();
                let id = warfare::identifier_text(created.as_message().unwrap(),"project");
                let uuid = crate::services::projects::model::uuid(&id).unwrap();
                warfare::request(&scene,&project_request("Commit",Some(&uuid)),3,at).await;
                wrong = Some(id);
            }
            let event = warfare::complete(&scene,&site,3,defending,now()).await;
            producers::consume(&scene).await;
            producers::consume(&scene).await;
            let resources = crate::services::projects::Resources::from_world(&scene.gateway.world).unwrap();
            crate::services::projects::terminal::advance(&resources, &id, now()).await.unwrap();
            let row = projects::instances::get(&scene.db,&id).await.unwrap().unwrap();
            assert_eq!((row.version.as_str(),row.progress,row.status.as_str()),("1.1.0",1,"completed"));
            let participant = projects::participants::get(&scene.db,&id,scene.actor(3)).await.unwrap().unwrap();
            assert_eq!(participant.progress,1);
            assert!(matches!(crate::dao::progress::delivery(&scene.db,&crate::progress::DeliveryKey {consumer_key:"corporation-projects".into(),event_id:event.event_id}).await.unwrap(),crate::dao::progress::DeliveryState::Applied));
            let balance = infinity_economy::wallets::balance(&scene.db,scene.actor(3)).await.unwrap();
            let claim = project_request("RedeemReward",Some(&uuid));
            warfare::request(&scene,&claim,3,now()).await;
            warfare::request(&scene,&claim,3,now()).await;
            assert_eq!(infinity_economy::wallets::balance(&scene.db,scene.actor(3)).await.unwrap(),balance.checked_add(IskAmount::from_cents(1).unwrap()).unwrap());
            let rights = projects::participants::entitlements(&scene.db,&id,scene.actor(3)).await.unwrap();
            assert_eq!(rights.len(),1);
            assert_eq!((rights[0].earned,rights[0].paid,rights[0].redeemed_units),(IskAmount::from_cents(1).unwrap(),IskAmount::from_cents(1).unwrap(),1));
            captured_claims.push((format!("freelance-fw-{index}"), claim));
        }
        let wrong = wrong.unwrap();
        assert_eq!(projects::instances::get(&scene.db,&wrong).await.unwrap().unwrap().progress,0);
        assert!(projects::participants::entitlements(&scene.db,&wrong,scene.actor(3)).await.unwrap().is_empty());
        let settled_balance = infinity_economy::wallets::balance(&scene.db,scene.actor(3)).await.unwrap();
        let records = captured_claims.iter().flat_map(|(id, request)| warfare::claim_records(id, request, scene.actor(3))).collect();
        let mut capture = Capture::freeze("freelance-fw", "natural FW terminals, external participant project drain and actual claims; gateway replay responses and unmodified notification frames", records);
        warfare::capture_frames(&mut scene, &capture);
        for (id, request) in captured_claims {
            warfare::captured_claim(&scene, &mut capture, &id, &request, 3, now()).await;
            warfare::capture_frames(&mut scene, &capture);
        }
        assert_eq!(infinity_economy::wallets::balance(&scene.db,scene.actor(3)).await.unwrap(),settled_balance);
        capture.finish();
        eprintln!("FW_FREELANCE_GATEWAY_CAPTURE_COMPLETE");
    }).await;
    scene.cleanup().await;
    if let Err(error)=outcome {std::panic::resume_unwind(error);}
}
