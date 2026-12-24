//! Funded corporation FW projects consume natural terminals and pay earned rights.
use super::*;
use super::super::warfare;

#[tokio::test]
#[ignore = "requires dedicated initialized SDE database, serialized Lua publication and external flock"]
async fn real_fw_capture_defense_projects_drain_and_claim() {
    const CHILD: &str = "INFINITY_FW_CORPORATION_CONSUMER_CHILD";
    if std::env::var_os(CHILD).is_none() {
        assert!(capture::child("services::projects::tests::producers::warfare::real_fw_capture_defense_projects_drain_and_claim").env(CHILD,"1").status().unwrap().success());
        return;
    }
    let mut scene = Scene::warfare(false).await;
    let outcome = crate::tests::catch_scenario(async {
        let at = infinity_core::time::filetime_now();
        let mut ids = Vec::new();
        for (index, method, wire) in [(0x91,"CaptureFacWarComplex","fw_capture"),(0x92,"DefendFacWarComplex","fw_defend"),(0x93,"EarnLoyaltyPoints","earned_loyaltypoints")] {
            let goal = Goal::new(&scene,index,method,wire,if index==0x93 {u64::MAX}else{1},None,false,at,None);
            let request = if index==0x93 {goal.create.request} else {goal.funded(&scene).create.request};
            let reply = warfare::request(&scene,&request,0,at).await;
            ids.push(warfare::identifier_text(&reply,"goal"));
        }
        let mut earned_lp = 0_u64;
        let mut captured_claims = Vec::new();
        for (index, defending) in [(0,false),(1,true)] {
            let site = warfare::site(&scene,infinity_core::time::filetime_now()).await;
            let faction = if defending {site.owner_id} else {*scene.gateway.world.sde().facwar.warzone(site.system_id).unwrap().factions.iter().find(|&&f|f!=site.owner_id).unwrap()};
            let issuer = scene.gateway.world.sde().facwar.militia_corporation(faction).unwrap();
            let before = infinity_social::standings::lp_balance(&scene.db,scene.actor(0),issuer).await.unwrap();
            let event = warfare::complete(&scene,&site,0,defending,infinity_core::time::filetime_now()).await;
            earned_lp += u64::try_from(infinity_social::standings::lp_balance(&scene.db,scene.actor(0),issuer).await.unwrap()-before).unwrap();
            consume(&scene).await;
            consume(&scene).await;
            let resources = crate::services::projects::Resources::from_world(&scene.gateway.world).unwrap();
            crate::services::projects::terminal::advance(&resources, &ids[index], infinity_core::time::filetime_now()).await.unwrap();
            let row = projects::instances::get(&scene.db,&ids[index]).await.unwrap().unwrap();
            assert_eq!((row.version.as_str(),row.progress,row.status.as_str()),("2",1,"completed"));
            let opposite = projects::instances::get(&scene.db,&ids[1-index]).await.unwrap().unwrap();
            assert_eq!(opposite.progress,if defending {1}else{0},"capture and defense never cross-credit");
            receipts(&scene,&ids[index],0,1,1,Some(event.kind.as_str())).await;
            let balance = infinity_economy::wallets::balance(&scene.db,scene.actor(0)).await.unwrap();
            let identity = infinity_service::identity::Identity::from_session(&scene.pilots[0].client.session);
            crate::services::projects::rewards::redeem(&resources,&identity,&ids[index]).await.unwrap();
            crate::services::projects::rewards::redeem(&resources,&identity,&ids[index]).await.unwrap();
            assert_eq!(infinity_economy::wallets::balance(&scene.db,scene.actor(0)).await.unwrap(),balance.checked_add(IskAmount::from_cents(1).unwrap()).unwrap());
            let pools = projects::pools::for_project(&scene.db,&ids[index]).await.unwrap();
            assert_eq!((pools[0].reserved,pools[0].allocated,pools[0].paid),(IskAmount::from_cents(1).unwrap(),IskAmount::from_cents(1).unwrap(),IskAmount::from_cents(1).unwrap()));
            let claim = corp_request("RedeemMyRewards", &crate::services::projects::model::uuid(&ids[index]).unwrap());
            captured_claims.push((format!("corporation-fw-{index}"), claim));
        }
        assert!(earned_lp>0);
        let lp = projects::instances::get(&scene.db,&ids[2]).await.unwrap().unwrap();
        assert_eq!(lp.progress,earned_lp,"only positive tax-net LP, not the gross authored pool");
        let settled_balance = infinity_economy::wallets::balance(&scene.db,scene.actor(0)).await.unwrap();
        let records = captured_claims.iter().flat_map(|(id, request)| warfare::claim_records(id, request, scene.actor(0))).collect();
        let mut capture = Capture::freeze("fw-corporation", "natural FW terminals, production project drain and actual funded claims; gateway replay responses and unmodified notification frames", records);
        warfare::capture_frames(&mut scene, &capture);
        for (id, request) in captured_claims {
            warfare::captured_claim(&scene, &mut capture, &id, &request, 0, infinity_core::time::filetime_now()).await;
            warfare::capture_frames(&mut scene, &capture);
        }
        assert_eq!(infinity_economy::wallets::balance(&scene.db,scene.actor(0)).await.unwrap(),settled_balance);
        capture.finish();
        eprintln!("FW_CORPORATION_GATEWAY_CAPTURE_COMPLETE");
    }).await;
    scene.cleanup().await;
    if let Err(error)=outcome {std::panic::resume_unwind(error);}
}
