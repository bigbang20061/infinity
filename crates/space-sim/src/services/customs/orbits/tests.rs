//! Stable, obstacle-aware placement behind planetInfoSvc.py. No map I/O.
use super::*;
#[test]
fn occupied_radial_uses_clear_point_at_same_altitude(){
    let p=Planet{id:40000001,center:[1e10,0.0,0.0],radius:2_000_000.0};
    let origin=Some([1e10+p.radius,0.0,0.0]);
    let first=place(p,origin,8000.0,&[]).unwrap();
    let blocked=[(first,30000.0)];
    let next=place(p,origin,8000.0,&blocked).unwrap();
    assert!(space::dist(next,first)>38000.0);
    assert!((space::dist(next,p.center)-p.radius-ALTITUDE).abs()<0.001);
    assert_eq!(place(p,origin,8000.0,&blocked),Some(next));
    assert!(place(p,None,8000.0,&[(p.center,p.radius+ALTITUDE)]).is_none());
}
