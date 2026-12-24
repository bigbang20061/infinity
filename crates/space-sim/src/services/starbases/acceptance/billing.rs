//! moonmining.py fuel and notificationUtil.py alert consumers. Drives the
//! registered deadline handler with durable game.jobs payloads, not a mocked
//! balance or clock. No scheduler polling or process restart is required.
use super::*;
use infinity_storage::jobs::Job;

const HOUR: i64 = 3_600_000;

async fn scheduled(db:&Db,row:&Tower) -> Job {
    let due = row.due_ms.unwrap();
    let key = format!("starbase.deadline:{}:{}:{due}",row.item_id,row.generation);
    let job = dao::jobs::lock_job(db,&key).await.unwrap().expect("missing durable tower deadline");
    assert_eq!(job.due_at,filetime_from_unix_ms(due));
    job
}

impl Pilot {
    /// Translate the whole pending interval and requeue it in one commit.
    /// Preserve the phase, duration, generation and all actual inventory.
    pub(super) async fn deadline(&self,id:i64,phase:&str,late:i64,cold:bool) -> i64 {
        let db = &self.client.db;
        let mut row = self.row(id,phase).await;
        let original = scheduled(db,&row).await;
        let due = now_ms()-late-1000;
        let shift = row.due_ms.unwrap()-due;
        row.started_ms = row.started_ms.map(|start|start-shift);
        row.due_ms = Some(due);
        if phase=="reinforced" {
            let mut settings=Settings::load(&row).unwrap();
            settings.reinforced_until=settings.reinforced_until.map(|v|v-shift);
            settings.fuel_due=settings.fuel_due.map(|v|v-shift);
            row.settings=serde_json::to_string(&settings).unwrap();
        }
        db.transaction(|tx,_:&mut ()| {
            let (row,key) = (row.clone(),original.id.clone());
            Box::pin(async move {
                assert_eq!(scheduler::cancel(tx,&key).await?,1);
                assert!(store::save(tx,&row).await?.is_some());
                jobs::schedule(tx,&row).await?;
                Ok::<_,CallError>(())
            })
        },|(),()|async move {Ok(())}).await.unwrap();
        let job = scheduled(db,&row).await;
        let key = job.id.clone();
        let world = if cold {World::new(db.clone(),self.client.sde.clone(),1)} else {self.client.world.clone()};
        let handler = registration().handler;
        // A redelivered lease must neither charge again nor duplicate alerts.
        handler(db.clone(),world.clone(),job).await.unwrap();
        handler(db.clone(),world.clone(),scheduled(db,&row).await).await.unwrap();
        if cold {assert_eq!(world.with(self.system,|_|()).await,None);}
        assert_eq!(scheduler::cancel(db,&key).await.unwrap(),1);
        due
    }

    async fn effect(&mut self,id:i64,method:&str,effect:i64) -> CallResult {
        self.rpc("dogmaLM",method,&[Int(id),Int(effect)],None,Value::None).await
    }

    async fn transfer(&mut self,item:i64,from:i64,to:i64,flag:i32) -> CallResult {
        self.rpc("invInventory","Add",&[Int(item),Int(from)],Some(to),
            Value::Dict(vec![(Value::str("flag"),Int(flag.into()))])).await
    }

    async fn stock(&self,id:i64,block:i32,blocks:i64,charter:i32,papers:i64) {
        let contents = load_items(&self.client.db,&self.client.sde,ItemQuery::Location(id)).await.unwrap();
        let mut actual:Vec<_> = contents.into_iter().map(|item| {
            assert_eq!(item.owner_id,self.corp);
            (item.flag_id,item.type_id,item.quantity)
        }).collect();
        let mut expected = vec![(0,block,blocks),(122,16275,7)];
        if papers>0 {expected.push((0,charter,papers));}
        expected.sort();actual.sort();
        assert_eq!(actual,expected);
    }

    pub(super) async fn billing(&mut self,id:i64,moon:i64,ty:i32) {
        let sde = self.client.sde.clone();
        let spec = sde.starbases.deployable(ty).unwrap();
        let faction = sde.map.system(self.system).unwrap().faction_id.unwrap();
        let fuel = spec.resources.iter().find(|r|r.purpose==1 && r.faction_id.is_none()).unwrap();
        let block = fuel.type_id;
        let charter = spec.resources.iter().find(|r|r.purpose==1 && r.faction_id==Some(faction)).unwrap().type_id;
        assert!(spec.fuel(0.45,Some(faction)).any(|r|r.type_id==charter));
        assert!(!spec.fuel(0.44999,Some(faction)).any(|r|r.type_id==charter));
        assert_eq!(self.pos("GetConsumptionFactor",&[Int(id)]).await.unwrap(),Value::Float(1.0));
        let alliance = self.claim().await;
        assert_eq!(self.pos("GetConsumptionFactor",&[Int(id)]).await.unwrap(),Value::Float(0.75));
        let cost = (3*i64::from(fuel.quantity)+3)/4;
        let (tx,mut events) = tokio::sync::mpsc::unbounded_channel();
        self.client.world.register_pilot(self.owner.character,tx);
        let blocks = self.cargo(block,5*cost+1).await;
        let papers = self.cargo(charter,5).await;
        let stront = self.cargo(16275,7).await;
        refusal(self.transfer(stront,self.ship,id,0).await);
        refusal(self.transfer(blocks,self.ship,id,122).await);
        self.transfer(stront,self.ship,id,122).await.unwrap();
        self.transfer(blocks,self.ship,id,0).await.unwrap();
        refusal(self.effect(id,"Activate",901).await);
        self.transfer(papers,self.ship,id,0).await.unwrap();
        for (flag,count) in [(0,2),(122,1)] {
            let list = self.rpc("invInventory","List",&[Int(flag)],Some(id),Value::None).await.unwrap();
            assert_eq!(list.items().unwrap().len(),count);
            capture(if flag==0 {"FuelBay"} else {"StrontiumBay"},&list);
        }
        refusal(self.effect(id,"Activate",1023).await);
        self.effect(id,"Activate",901).await.unwrap();
        self.stock(id,block,5*cost+1,charter,5).await;
        let first = self.deadline(id,"onlining",0,false).await;
        super::super::field::tests::committed(&self.client,id).await;
        // Password changes require a live observer outside the field.
        let (pilot, ship) = (self.owner.character, self.ship);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let (done, ready) = tokio::sync::oneshot::channel();
        let original = self.client.world.with(self.system, move |s| {
            let original = s.ball(ship).unwrap().pos;
            let mut outside = s.ball(id).unwrap().pos;
            outside[0] += 100_000.0;
            s.set_ball_position(ship, outside, |_, _| true);
            assert!(s.observe(pilot, ship, tx, done));
            original
        }).await.unwrap();
        assert!(tokio::time::timeout(std::time::Duration::from_secs(10), ready).await.unwrap().unwrap());
        assert!(self.client.world.after(self.system, 2_000).await);
        let reply = self.rpc("ship", "SetShipPassword", &[Value::unicode("False")], None, Value::None).await.unwrap();
        assert_eq!(reply, Value::None);
        capture("SetShipPassword", &reply);
        self.client.world.with(self.system, move |s| {
            s.set_ball_position(ship, original, |_, _| true);
        }).await.unwrap();
        assert!(self.client.world.after(self.system, 2_000).await);
        let online = self.row(id,"online").await;
        assert_eq!(online.due_ms,Some(first+HOUR));
        let stale = scheduled(&self.client.db,&online).await;
        self.effect(id,"Deactivate",901).await.unwrap();
        assert!(self.row(id,"anchored").await.due_ms.is_none());
        self.stock(id,block,4*cost+1,charter,4).await;
        self.effect(id,"Activate",901).await.unwrap();
        (registration().handler)(self.client.db.clone(),self.client.world.clone(),stale).await.unwrap();
        self.deadline(id,"onlining",0,false).await;
        self.stock(id,block,3*cost+1,charter,3).await;
        let next = self.deadline(id,"online",0,false).await;
        assert_eq!(self.row(id,"online").await.due_ms,Some(next+HOUR));
        self.stock(id,block,2*cost+1,charter,2).await;
        let mut notices = Vec::new();
        let mut changed = false;
        while let Ok((name,args)) = events.try_recv() {
            if name=="OnItemChange" && !changed {
                capture(&name,&Value::tuple(args));
                changed = true;
            } else if name=="OnNotificationReceived" && args[1]==Int(76) {
                assert_eq!(args[2],Int(self.corp));
                notices.push(args[4].as_text().unwrap().into_owned());
                capture(&name,&Value::tuple(args));
            }
        }
        assert!(changed);
        assert_eq!(notices.len(),3);
        // A real strike without enough secondary fuel penetrates armor.
        let row=self.row(id,"online").await;
        let strike=TowerHit{item_id:id,version:row.version,before:[1.0;3],after:[0.0,0.9,1.0],
            aggressor:self.owner.character,corp:self.corp,alliance:row.alliance_id,ship:None,weapon:None};
        let first=hit(&self.client.world,strike).await.unwrap().view.unwrap();
        assert_eq!((first.pos_state,first.hp),(4,strike.after));
        assert!(first.alert_ms.is_some());
        let repaired=hit(&self.client.world,TowerHit{version:first.version,aggressor:0,before:first.hp,after:[1.0;3],..strike}).await.unwrap().view.unwrap();
        let quiet=hit(&self.client.world,TowerHit{version:repaired.version,after:[0.8,1.0,1.0],..strike}).await.unwrap().view.unwrap();
        assert_eq!(quiet.alert_ms,first.alert_ms);
        loss::tests::terminal(&self.client.db, &sde, id, self.owner.character, block, charter, cost).await;
        let per_hour=spec.resources.iter().find(|v|v.purpose==4).unwrap().quantity;
        let secondary=self.cargo(16275,4*i64::from(per_hour)).await;
        self.transfer(secondary,self.ship,id,122).await.unwrap();
        let current=self.row(id,"online").await;
        let lethal=TowerHit{version:current.version,before:quiet.hp,after:[0.0;3],..strike};
        let view=hit(&self.client.world,lethal).await.unwrap().view.unwrap();
        assert!(hit(&self.client.world,lethal).await.is_err());
        assert_eq!((view.pos_state,view.hp,view.pos_delay_ms),(3,[0.25,1.0,1.0],4*HOUR));
        assert!(view.field_id.is_some());
        assert_eq!(view.field_id,first.field_id);
        let locked=self.row(id,"reinforced").await;
        assert_eq!(view.pos_timestamp,Some(filetime_from_unix_ms(locked.started_ms.unwrap()+4*HOUR)));
        assert_eq!(locked.due_ms,current.due_ms);
        let immune=hit(&self.client.world,TowerHit{version:view.version,before:view.hp,..lethal}).await.unwrap().view.unwrap();
        assert_eq!((immune.hp,immune.version),(view.hp,view.version));
        let mut damage=Vec::new();
        println!("TOWER_ALERT_CONTEXT {}", json!({
            "solarSystemID":self.system, "moonID":moon, "typeID":ty,
            "aggressorID":strike.aggressor, "aggressorCorpID":strike.corp,
            "aggressorAllianceID":strike.alliance, "health":[first.hp,view.hp]
        }));
        while let Ok((name,args))=events.try_recv(){
            if name=="OnNotificationReceived" && args[1]==Int(75) {
                damage.push(serde_json::from_str::<serde_json::Value>(&args[4].as_text().unwrap()).unwrap());
                capture(&name, &Value::tuple(args));
            }
        }
        assert_eq!(damage.len(),2);
        assert_eq!(damage[1],json!({"solarSystemID":self.system,"moonID":moon,"typeID":ty,
            "shieldValue":0.25,"armorValue":1.0,"hullValue":1.0,"aggressorID":self.owner.character,
            "aggressorCorpID":self.corp,"aggressorAllianceID":row.alliance_id}));
        self.stock(id,block,2*cost+1,charter,2).await;
        let stront=load_items(&self.client.db,&sde,ItemQuery::Location(id)).await.unwrap().into_iter()
            .find(|i|i.flag_id==122).unwrap().item_id;
        refusal(self.transfer(stront,id,self.ship,FLAG_CARGO).await);
        refusal(self.pos("SetTowerNotifications",&[Int(id),Bool(false),Bool(false)]).await);
        // Three periods overdue in a fresh World. Only two can be paid.
        self.deadline(id,"reinforced",2*HOUR,true).await;
        let arrears=self.row(id,"reinforced").await;
        let pending=Settings::load(&arrears).unwrap();
        assert_eq!(pending.fuel_due,None);
        assert_eq!(pending.field_id,view.field_id);
        assert_eq!(arrears.due_ms,pending.reinforced_until);
        self.stock(id,block,1,charter,0).await;
        self.deadline(id,"reinforced",0,true).await;
        let stopped = self.row(id,"anchored").await;
        assert_eq!(snapshot(&stopped).unwrap().field_id,None);
        assert_eq!((stopped.moon_id,stopped.due_ms),(Some(moon),None));
        self.stock(id,block,1,charter,0).await;
        let alerts = crate::dao::starbases::alerts(&self.client.db, self.owner.character, self.corp).await;
        assert_eq!(alerts.len(),4);
        for (notice,row) in notices.iter().zip(&alerts) {
            assert_eq!(notice, row.as_str());
        }
        for (alert,left) in alerts.iter().zip([4,3,2,0]) {
            let data:serde_json::Value = serde_json::from_str(alert).unwrap();
            let mut wants = [(block,left*cost+1),(charter,left)];
            wants.sort();
            let wants = wants.map(|(kind,count)|json!({"typeID":kind,"quantity":count}));
            assert_eq!(data,json!({"corpID":self.corp,"allianceID":alliance,"moonID":moon,"solarSystemID":self.system,"typeID":ty,"wants":wants}));
            println!("POS_NATIVE {}",json!({"typeID":76,"data":data}));
        }
        self.transfer(blocks,id,self.ship,FLAG_CARGO).await.unwrap();
        refusal(self.effect(id,"Activate",1023).await);
        self.transfer(stront,id,self.ship,FLAG_CARGO).await.unwrap();
        self.release(id,ty).await;
    }

    pub(super) async fn release(&mut self,id:i64,ty:i32) {
        self.effect(id,"Activate",1023).await.unwrap();
        assert!(self.row(id,"unanchoring").await.moon_id.is_some());
        refusal(self.rpc("ship","Scoop",&[Int(id)],None,Value::None).await);
        self.deadline(id,"unanchoring",0,false).await;
        assert!(self.row(id,"free").await.moon_id.is_none());
        self.retrieve(id,ty).await;
    }
}
