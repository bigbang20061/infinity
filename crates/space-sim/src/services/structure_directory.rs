//! RPC surface for `eve/client/script/ui/services/structure/structureDirectory.py`.
//! Active structures and profile permissions come from the directory; deployment owns
//! description writes. No war headquarters, cyno beacons or jump bridges are online.

use super::{Client, structures::directory::{self, Query}};
use infinity_service::call::{Call, CallResult, value_positive_id, value_id_list};
use marshal::Value;

pub(super) async fn dispatch(c: &Client, call: &Call<'_>) -> Option<CallResult> {
    let id = || value_positive_id(call.args.first()).unwrap_or_default();
    let query = match (call.service, call.method) {
        ("structureDirectory", "GetMyCharacterStructures") => Query::Region,
        ("structureDirectory", "GetMyCorporationStructures") => Query::Corporation,
        ("structureDirectory", "GetStructureMapData") => Query::Map(id()),
        ("structureDirectory", "GetStructureInfo") => Query::Info(id()),
        ("structureDirectory", "GetMyDockableStructures") => Query::System(id()),
        ("structureDirectory", "CheckMyDockingAccessToStructures") => Query::Requested(value_id_list(call.args.first())),
        ("structureDirectory", "GetStructureDescription") => Query::Description(id()),
        ("structureDirectory", "SetStructureDescription") => {
            let text = call.args.get(1).and_then(Value::as_text);
            return Some(directory::set_description(c, id(), text.as_deref()).await);
        }
        ("structureDirectory", "GetValidWarHQs" | "GetMyAccessibleOnlineCynoBeaconStructures"
            | "GetSolarSystemsWithBeacons" | "GetNearbyJumpBridges") => return Some(Ok(Value::list([]))),
        ("structureDirectory", "GetJumpBridgesWithMyAccess") => {
            return Some(Ok(Value::tuple([Value::list([]), Value::list([]), Value::list([])])));
        }
        _ => return None,
    };
    Some(directory::read(c, query).await)
}
