//! Real freighters for LaunchFromShip and invControllers.py. The shared ship
//! fixture is outside the services domain; use its character and corp helpers
//! plus the production piloted hull admission. No dock or travel simulation.
use super::*;
use services::{crimewatch::law::LawCold,ship::balls};
use infinity_core::time::filetime_now;

pub(super) async fn site(db:&Db,sde:&Sde) -> (i64,i64,i32,[f64;3]) {
    let spec = sde.types.iter().filter_map(|ty|sde.starbases.deployable(ty.type_id))
        .filter(|spec|spec.resources.iter().any(|r|r.purpose==1 && r.faction_id.is_none() && r.quantity%4!=0))
        .max_by_key(|spec|spec.resources.iter().filter(|r|r.purpose==1).map(|r|r.quantity).max()).unwrap();
    for system in sde.map.systems() {
        let Some(sec) = system.security.filter(|&n|n>=0.45) else {continue};
        if spec.fuel(sec,system.faction_id).count()!=2 {continue;}
        let id = system.solar_system_id;
        let Some(body) = sde.map.celestials(id).find(|m|m.group_id==Some(i64::from(GROUP_MOON)) && sde.celestial_radius(m)>500_000.0) else {continue};
        if !store::system(db,id).await.unwrap().is_empty() || dao::sovereignty::systems::read(db,id).await.unwrap().is_some() { continue; }
        let radius = f64::from(sde.celestial_radius(body));
        // Leave room for both hulls after the radial snap to 100 km.
        let berth = spec.radius + sde.types.get(20185).unwrap().radius.unwrap() + 1000.0;
        let position = [body.x.unwrap()+radius+spec.moon_anchor_distance-berth,body.y.unwrap(),body.z.unwrap()];
        return (id,body.item_id,spec.type_id,position);
    }
    panic!("no unoccupied charter system with a suitable moon");
}

impl Pilot {
    pub(super) async fn new(world:&Arc<World>,cfg:&Arc<infinity_config::Config>,system:i64,pos:[f64;3]) -> Self {
        let db = world.db();
        let sde = world.sde();
        let owner = fixture::create(db).await.unwrap();
        let me = owner.character;
        let station = sde.map.stations().next().unwrap().station_id;
        let corp = fixture::create_corporation(db,me,station).await.unwrap();
        fixture::assign_corporation(db,me,corp,CONFIG).await.unwrap();
        let map = sde.map.system(system).unwrap();
        dao::characters::ship::location(db,me,system,map.constellation_id.unwrap(),map.region_id.unwrap()).await.unwrap();
        // Charon: room to recover the complete tower catalogue without GM roles.
        let ship = dao::items::creation::positioned(db,20185,me,system,pos).await.unwrap();
        dao::items::ship_assembly::begin_new(db,&[ship]).await.unwrap();
        dao::characters::selection::set_ship(db,me,ship).await.unwrap();
        let login = crate::handshake::Login { user_id:owner.account,user_name:format!("tower-{me}"),role:0,client_id:me,session_id:me,language_id:"EN".into() };
        let (_,peer,mut client) = services::tests::connected_client(db.clone(),sde.clone(),world.clone(),cfg.clone(),login).await;
        client.session.apply(vec![("charid",Int(me)),("corpid",Int(corp)),("shipid",Int(ship)),
            ("corprole",Int(CONFIG)),("solarsystemid",Int(system)),("solarsystemid2",Int(system))]);
        let row = dao::items::space_ships::FreeShip { item_id:ship,type_id:20185,owner_id:me,corporation_id:corp,alliance_id:0,pos };
        world.system(system).await.unwrap();
        let cold = LawCold::acquire(world).await;
        let mut hull = balls::piloted(db,sde.clone(),&row,me,0.0).await.unwrap();
        balls::bind_law(&mut hull,world,&cold).await.unwrap();
        world.with(system,move |s|hull.install(s,|s,ball|s.add_ship(ball))).await.unwrap();
        Self {client,_peer:peer,owner,ship,corp,system}
    }

    // Overlay an isolated claim in this charter system to exercise the two
    // billing modifiers together. No Hub deployment or territorial capture.
    pub(super) async fn claim(&mut self) -> i64 {
        let db = &self.client.db;
        let now = filetime_now();
        let name = format!("Tower-{}",self.corp);
        let alliance = dao::alliances::create(db,&name,&name,"","",self.corp,self.owner.character,now).await.unwrap();
        dao::alliances::set_corporation_alliance(db,self.corp,Some(alliance),now).await.unwrap();
        crate::dao::starbases::claim(db, self.system, self.corp, alliance, now).await;
        self.client.session.apply(vec![("allianceid",Int(alliance))]);
        alliance
    }

    pub(super) async fn cleanup(self) {
        let db = &self.client.db;
        let me = self.owner.character;
        self.client.world.remove_ball(self.system,self.ship).await;
        self.client.world.flush_positions().await.unwrap();
        crate::dao::starbases::cleanup(db, self.system, self.corp, me).await;
        fixture::cleanup_corporation(db,self.corp,&[me],0).await.unwrap();
        fixture::cleanup(db,self.owner).await.unwrap();
    }
}
