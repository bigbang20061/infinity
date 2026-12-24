//! structureSettingsWnd saves a complete list of (setting, value, group) tuples.
//! Decode before taking locks; malformed rows must never become implicit deletions.
use super::*;

pub(super) enum Request {
    List,
    Create(String, String),
    Existing(i64, Action),
}

pub(super) enum Action {
    Update(String, String),
    Duplicate,
    Delete,
    Default,
    Read,
    Save(Vec<Setting>),
    Assign(Vec<i64>),
}

fn text(value: &Value, min: usize, max: usize) -> Result<String, CallError> {
    let invalid = || notify_error(msg::INVALID_TEXT);
    let s = value.as_text().ok_or_else(invalid)?;
    let s = s.trim();
    if !(min..=max).contains(&s.chars().count()) || s.contains('\0') { return Err(invalid()); }
    Ok(s.to_owned())
}

fn rows(data: &[Value]) -> Result<Vec<Setting>, CallError> {
    let mut keys = BTreeSet::new();
    data.iter().map(|row| {
        let Value::Tuple(fields) = row else { return Err(invalid()); };
        let [Value::Int(id), amount, Value::Int(group)] = fields.as_slice() else { return Err(invalid()); };
        if *group <= 0 || !keys.insert((*id, *group)) { return Err(invalid()); }
        let value = match amount {
            Value::Int(n) => *n as f64,
            Value::Float(n) => *n,
            _ => return Err(invalid()),
        };
        Ok(Setting { setting_id: *id, group_id: *group, value: spec::from_wire(*id, value)?.map(SettingValue::to_storage) })
    }).collect()
}

fn ids(data: &Value) -> Result<Vec<i64>, CallError> {
    let mut ids = BTreeSet::new();
    for item in data.items().ok_or_else(invalid)? {
        match item {
            Value::Int(id) if *id > 0 => { ids.insert(*id); }
            _ => return Err(invalid()),
        }
    }
    if ids.is_empty() { return Err(invalid()); }
    Ok(ids.into_iter().collect())
}

pub(super) fn decode(call: &Call<'_>) -> Result<Option<Request>, CallError> {
    let existing = |id: &Value, action| match id {
        Value::Int(id) if *id > 0 => Ok(Request::Existing(*id, action)),
        _ => Err(binding_error()),
    };
    let args = call.args;
    Ok(Some(match call.method {
        "GetProfiles" => { if !args.is_empty() { return Err(invalid()); } Request::List }
        "CreateProfile" => {
            let [name, desc] = args else { return Err(invalid()); };
            Request::Create(text(name, 1, 30)?, text(desc, 0, 200)?)
        }
        "UpdateProfile" => {
            let [id, name, desc] = args else { return Err(invalid()); };
            existing(id, Action::Update(text(name, 1, 30)?, text(desc, 0, 200)?))?
        }
        "ChangeProfiles" => {
            let [structures, id] = args else { return Err(invalid()); };
            existing(id, Action::Assign(ids(structures)?))?
        }
        "SaveProfileSettings" => {
            let [id, Value::List(data)] = args else { return Err(invalid()); };
            existing(id, Action::Save(rows(data)?))?
        }
        method => {
            let action = match method {
                "DeleteProfile" => Action::Delete,
                "DuplicateProfile" => Action::Duplicate,
                "SetDefaultProfile" => Action::Default,
                "GetProfileSettings" => Action::Read,
                _ => return Ok(None),
            };
            let [id] = args else { return Err(invalid()); };
            existing(id, action)?
        }
    }))
}
