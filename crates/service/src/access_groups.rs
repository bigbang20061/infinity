//! ownergroups/ownergroupConst.py. Canonical corporation ACLs are live rosters;
//! personal groups resolve explicit exclusions before any positive grant.
use crate::{call::{CallError, notify_error}, corporation};
use infinity_core::{consts::ROLE_DIRECTOR, messages};
use infinity_storage::{Executor, dao::{self, access_groups::{self, Member}}};

pub const NONE: i32 = -1;
pub const MEMBER: i32 = 0;
pub const MANAGER: i32 = 1;
pub const ADMIN: i32 = 2;
pub const EXCLUDED: i32 = 3;
pub const PUBLIC: i64 = 0;

#[derive(Clone, Copy, Debug)]
pub struct AccessSubject {
    pub character_id: i64,
    pub corporation_id: i64,
    pub alliance_id: Option<i64>,
    pub is_live_player_corp: bool,
    pub is_effective_director: bool,
}

impl AccessSubject {
    pub(crate) fn entities(&self) -> impl Iterator<Item=i64> {
        [self.character_id, self.corporation_id].into_iter().chain(self.alliance_id).chain([PUBLIC])
    }

    // Rows are restricted to entities() in both DAO queries.
    pub(crate) fn resolve(&self, creator: i64, rows: &[Member]) -> i32 {
        use infinity_core::consts::{MIN_PLAYER_CORPORATION_ID, MAX_PLAYER_CORPORATION_ID};
        if (MIN_PLAYER_CORPORATION_ID..=MAX_PLAYER_CORPORATION_ID).contains(&creator) {
            if !self.is_live_player_corp || creator != self.corporation_id { return NONE; }
            return if self.is_effective_director { ADMIN } else { MEMBER };
        }
        if rows.iter().any(|r| r.membership_type == EXCLUDED) { return EXCLUDED; }
        for id in self.entities() {
            if let Some(row) = rows.iter().find(|r| r.member_id == id) {
                return if id == self.character_id { row.membership_type }
                    else if (MEMBER..=ADMIN).contains(&row.membership_type) { MEMBER } else { NONE };
            }
        }
        NONE
    }
}

pub async fn load_subject(ex: &(impl Executor + ?Sized), character_id: i64) -> Result<Option<AccessSubject>, CallError> {
    let Some(current) = corporation::load(ex, character_id).await? else { return Ok(None); };
    let corporation_id = current.corporation;
    Ok(Some(AccessSubject {
        character_id, corporation_id,
        alliance_id: dao::alliances::live_corporation_alliance(ex, corporation_id).await?.flatten(),
        is_live_player_corp: current.live,
        is_effective_director: corporation::allows(&current, corporation_id, ROLE_DIRECTOR),
    }))
}

pub async fn membership(ex: &(impl Executor + ?Sized), character: i64, group: i64) -> Result<i32, CallError> {
    let row = access_groups::group(ex, group).await?
        .ok_or_else(|| notify_error(messages::access_groups::MISSING))?;
    let Some(subject) = load_subject(ex, character).await? else { return Ok(NONE); };
    let rows = if access_groups::corporations::owned(&row) { Vec::new() } else {
        access_groups::matching_members(ex, group, &subject.entities().collect::<Vec<_>>()).await?
    };
    Ok(subject.resolve(row.creator_id, &rows))
}
