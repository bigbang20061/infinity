//! One snapshot of candidate settings and matching ACL members. Preserve
//! canonical corporation groups even though they have no explicit roster.
use crate::{Executor, Error, dao::access_groups::Member};
use tokio_postgres::Row;

pub struct Match {
    pub owner_corp_id: i64,
    pub profile_id: i64,
    pub setting_id: i64,
    pub group_id: i64,
    pub creator_id: i64,
    pub value: Option<String>,
    pub member: Option<Member>,
}
impl Match {
    fn from_row(r: &Row) -> Self {
        Self {
            owner_corp_id: r.get("owner_corp_id"), profile_id: r.get("profile_id"),
            setting_id: r.get("setting_id"), group_id: r.get("group_id"),
            creator_id: r.get("creator_id"), value: r.get("value"),
            member: r.get::<_, Option<i64>>("member_id").map(|member_id| Member {
                member_id, membership_type: r.get("membership_type"),
            }),
        }
    }
}

pub async fn matches(ex: &(impl Executor + ?Sized), keys: &[(i64,i64,i64)], entities: &[i64]) -> Result<Vec<Match>, Error> {
    let owners: Vec<_> = keys.iter().map(|k| k.0).collect();
    let profiles: Vec<_> = keys.iter().map(|k| k.1).collect();
    let settings: Vec<_> = keys.iter().map(|k| k.2).collect();
    let rows = ex.query("SELECT p.owner_corp_id, p.profile_id, s.setting_id, s.group_id, g.creator_id,
            s.value::text AS value, m.member_id, m.membership_type
        FROM unnest($1::bigint[], $2::bigint[], $3::bigint[]) AS k(owner_corp_id, profile_id, setting_id)
        JOIN game.structure_profiles p USING (owner_corp_id, profile_id)
        JOIN game.structure_profile_settings s USING (profile_id, setting_id)
        JOIN game.access_groups g USING (group_id)
        LEFT JOIN game.access_group_members m ON m.group_id = g.group_id AND m.member_id = ANY($4::bigint[])
        ORDER BY s.group_id, p.profile_id, s.setting_id", &[&owners, &profiles, &settings, &entities]).await?;
    Ok(rows.iter().map(Match::from_row).collect())
}
