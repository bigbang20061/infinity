//! UTC daily faction warfare counters for facWarMgr dashboard queries.
//! Uses game.fw_statistics with historical owner/faction dimensions; does not infer events.
use crate::{Error, Executor};
use infinity_core::{consts::FILETIME_DAY, time::filetime_day_start};
/// Client dashboard owner grouping, character/corporation/alliance respectively.
pub const CHARACTER: i64 = 1;
pub const CORPORATION: i64 = 2;
pub const ALLIANCE: i64 = 3;
/// Gregorian calendar week length; FILETIME's epoch is Monday, 1601-01-01 UTC.
const DAYS_PER_WEEK: i64 = 7;
#[derive(Clone, Debug, Default)]
pub struct Statistics { pub kills_y: i64, pub kills_lw: i64, pub kills_total: i64, pub vp_y: i64, pub vp_lw: i64, pub vp_total: i64 }
impl Statistics {
    fn from_row(row: &tokio_postgres::Row) -> Self {
        Self { kills_y: row.get("kills_y"), kills_lw: row.get("kills_lw"), kills_total: row.get("kills_total"), vp_y: row.get("vp_y"), vp_lw: row.get("vp_lw"), vp_total: row.get("vp_total") }
    }
}
fn windows(now: i64) -> (i64, i64, i64) {
    let today = filetime_day_start(now);
    let week = today - (today / FILETIME_DAY).rem_euclid(DAYS_PER_WEEK) * FILETIME_DAY;
    (today - FILETIME_DAY, week - DAYS_PER_WEEK * FILETIME_DAY, week)
}
const OWNER_TOTALS: &str = "SELECT
    COALESCE(SUM(kills) FILTER(WHERE day=$3),0)::bigint AS kills_y,
    COALESCE(SUM(kills) FILTER(WHERE day>=$4 AND day<$5),0)::bigint AS kills_lw,
    COALESCE(SUM(kills),0)::bigint AS kills_total,
    COALESCE(SUM(victory_points) FILTER(WHERE day=$3),0)::bigint AS vp_y,
    COALESCE(SUM(victory_points) FILTER(WHERE day>=$4 AND day<$5),0)::bigint AS vp_lw,
    COALESCE(SUM(victory_points),0)::bigint AS vp_total
    FROM game.fw_statistics WHERE owner_kind=$1 AND ($2::bigint IS NULL OR owner_id=$2) GROUP BY owner_id";
pub async fn read(ex: &(impl Executor + ?Sized), kind: i64, owner: i64, now: i64) -> Result<Statistics, Error> {
    let (yesterday, last_week, week) = windows(now);
    Ok(ex.query_opt(OWNER_TOTALS, &[&kind,&Some(owner),&yesterday,&last_week,&week]).await?.as_ref().map(Statistics::from_row).unwrap_or_default())
}
/// Per-counter highest owner totals and all-owner totals, after historical factions
/// have been summed per owner. This is not the current caller's personal totals.
pub async fn top_and_all(ex: &(impl Executor + ?Sized), kind: i64, now: i64) -> Result<(Statistics, Statistics), Error> {
    static SQL: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!(
        "WITH owners AS ({OWNER_TOTALS})
        SELECT true AS is_top,
            COALESCE(MAX(kills_y),0)::bigint AS kills_y, COALESCE(MAX(kills_lw),0)::bigint AS kills_lw,
            COALESCE(MAX(kills_total),0)::bigint AS kills_total, COALESCE(MAX(vp_y),0)::bigint AS vp_y,
            COALESCE(MAX(vp_lw),0)::bigint AS vp_lw, COALESCE(MAX(vp_total),0)::bigint AS vp_total FROM owners
        UNION ALL SELECT false AS is_top,
            COALESCE(SUM(kills_y),0)::bigint AS kills_y, COALESCE(SUM(kills_lw),0)::bigint AS kills_lw,
            COALESCE(SUM(kills_total),0)::bigint AS kills_total, COALESCE(SUM(vp_y),0)::bigint AS vp_y,
            COALESCE(SUM(vp_lw),0)::bigint AS vp_lw, COALESCE(SUM(vp_total),0)::bigint AS vp_total FROM owners"
    ));
    let (yesterday, last_week, week) = windows(now);
    let rows = ex.query(SQL.as_str(), &[&kind,&None::<i64>,&yesterday,&last_week,&week]).await?;
    let mut top = Statistics::default();
    let mut all = Statistics::default();
    for row in rows {
        if row.get::<_, bool>("is_top") { top = Statistics::from_row(&row); }
        else { all = Statistics::from_row(&row); }
    }
    Ok((top, all))
}
pub async fn add(ex: &(impl Executor + ?Sized), day: i64, kind: i64, owner: i64, faction: i64, kills: i64, vp: i64) -> Result<(), Error> {
    ex.execute("INSERT INTO game.fw_statistics(day,owner_kind,owner_id,faction_id,kills,victory_points) VALUES($1,$2,$3,$4,$5,$6) ON CONFLICT(day,owner_kind,owner_id,faction_id) DO UPDATE SET kills=game.fw_statistics.kills+EXCLUDED.kills,victory_points=game.fw_statistics.victory_points+EXCLUDED.victory_points", &[&day,&kind,&owner,&faction,&kills,&vp]).await?;
    Ok(())
}
