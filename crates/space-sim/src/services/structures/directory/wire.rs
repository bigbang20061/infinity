//! Directory rows for `eve/client/script/ui/structure/structureBrowser/controllers/structureEntryController.py`
//! and map positions for `eve/client/script/ui/shared/maps/mapSvc.py`. Reads active
//! structure records; no service modules, fuel, scheduled reinforce changes or war HQs.

use super::{Structure, Value};
use infinity_service::values::keyval;

fn fields(row: &Structure, owner: bool) -> impl Iterator<Item = (&'static str, Value)> {
    let public = [
        ("structureID", Value::Int(row.structure_id)),
        ("typeID", Value::Int(row.type_id)),
        ("solarSystemID", Value::Int(row.solar_system_id)),
        ("ownerID", Value::Int(row.owner_corp_id)),
        ("state", Value::Int(row.state)),
        ("upkeepState", Value::Int(row.upkeep_state)),
        ("services", Value::Dict(vec![])),
    ];
    let management = owner.then(|| [
        ("profileID", Value::Int(row.profile_id)),
        ("fuelExpires", row.fuel_expires_at.map_or(Value::None, Value::Int)),
        ("timerEnd", row.timer_end.map_or(Value::None, Value::Int)),
        ("unanchoring", row.unanchor_at.map_or(Value::None, Value::Int)),
        ("liquidOzoneQty", Value::Int(0)),
        ("wars", Value::list([])),
        ("reinforce_weekday", Value::Int(row.reinforce_weekday)),
        ("reinforce_hour", Value::Int(row.reinforce_hour)),
        ("next_reinforce_weekday", Value::None),
        ("next_reinforce_hour", Value::None),
        ("next_reinforce_apply", Value::None),
    ]);
    public.into_iter().chain(management.into_iter().flatten())
}

pub(super) fn listing<'a>(rows: impl Iterator<Item = &'a Structure>, owner: bool) -> Value {
    Value::Dict(rows.map(|row| {
        let data = fields(row, owner).map(|(key, value)| (Value::str(key), value)).collect();
        (Value::Int(row.structure_id), Value::Dict(data))
    }).collect())
}

fn position(row: &Structure) -> [(&'static str, Value); 4] {
    [
        ("itemID", Value::Int(row.structure_id)),
        ("x", Value::Float(row.x)),
        ("y", Value::Float(row.y)),
        ("z", Value::Float(row.z)),
    ]
}

pub(super) fn location(row: &Structure) -> Value {
    keyval(position(row))
}

pub(super) fn info(row: &Structure, owner: bool) -> Value {
    keyval(fields(row, owner).chain(position(row)).chain([
        ("itemName", Value::unicode(row.name.as_str())),
        ("inSpace", Value::Bool(true)),
    ]))
}
