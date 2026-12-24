//! Request-scoped pinning of authenticated ESS content.
//! The Registry owns compilation and retained versions; services read its frozen
//! policy and never read authored files or execute Lua during actor work.
use crate::lua::{self, content::{PinnedPolicy, ess::Policy}};
use infinity_service::call::{CallError, db_err};

pub(crate) fn prepare() -> Result<PinnedPolicy, CallError> {
    let pin = lua::content_policy(lua::content::ess::NAMESPACE)?;
    let admission = lua::admit_content(&pin)?;
    Ok(admission.policy().clone())
}

pub(crate) fn rules(pin: &PinnedPolicy) -> Result<&Policy, CallError> {
    pin.ess().map(|policy| policy.as_ref())
        .ok_or_else(|| db_err(anyhow::anyhow!("invalid ESS policy domain")))
}
