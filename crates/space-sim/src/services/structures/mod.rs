//! structureProfiles and structureSettings for the structure browser and deployment UI.
//! Instance state comes only from the bindings DAO; settings do not create instances.
use crate::client::Client;
use infinity_service::call::{Call, CallResult};

mod profiles;
mod settings;
mod notifications;
pub(crate) use notifications::AccessChange;
#[cfg(all(test, feature = "tests-social"))]
mod tests;

pub(super) async fn dispatch(c: &mut Client, call: &Call<'_>) -> Option<CallResult> {
    match call.service {
        "structureProfiles" => profiles::dispatch(c, call).await,
        "structureSettings" => settings::dispatch(c, call).await,
        "structureDeployment" if matches!(call.method, "RenameStructure" | "Unanchor" | "CancelUnanchor" | "Anchor") => {
            Some(deployment::handle(c, call).await)
        }
        _ => None,
    }
}

pub mod deployment;
pub(super) mod directory;
