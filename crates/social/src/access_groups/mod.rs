//! Access groups for structure editors, shared bookmarks and freelance admission.
//! Default player-corporation groups are lazily persisted with unique corporation
//! creators. Members and administrators always reflect the active roster and roles.
//! Structure profiles share the same authority. Affiliation changes apply at next lookup.
pub mod authority;
mod owner_group_manager;

use std::sync::OnceLock;
use tokio::sync::{Mutex, MutexGuard};
use infinity_service::{call::{Call, CallResult}, outbox::Notifications};
use infinity_storage::transaction::TransactionContext;
use infinity_core::session::Session;
use infinity_sde::Sde;
use marshal::Value;
use std::sync::Arc;

pub use infinity_service::access_groups::{ADMIN, MEMBER};
pub(crate) use infinity_service::access_groups::{NONE, MANAGER, EXCLUDED, PUBLIC};

/// Runtime-owned gateway encoding for committed ACL deletion; social owns authority.
pub trait AclNotices: Notifications {
    fn structure_access_changed(&mut self, affected: &[infinity_storage::dao::structures::bindings::AffectedStructure], docking_profiles: &std::collections::BTreeSet<i64>);
    fn freelance_acl_deleted(&mut self, project: &str, acl: i64, characters: &[i64]) -> Result<(), infinity_service::call::CallError>;
}
/// Serializes commits and notifications so revocation cannot be overtaken by an older
/// update. Shared reads also hold this gate so an old read cannot refill an evicted cache.
pub async fn lock() -> MutexGuard<'static, ()> {
    static GATE: OnceLock<Mutex<()>> = OnceLock::new();
    GATE.get_or_init(|| Mutex::new(())).lock().await
}

pub async fn dispatch<C, O, D, P>(db: &C, session: &Session, sde: &Arc<Sde>, online: P, call: &Call<'_>, dispatch: D) -> Option<CallResult>
where C: TransactionContext<O>, O: Default + AclNotices, D: Fn(Value, O) -> CallResult + Sync, P: FnOnce() -> Vec<i64> + Send {
    if call.service != "ownerGroupManager" { return None; }
    let context = Context { db, session, sde };
    owner_group_manager::dispatch(&context, call, online, &dispatch).await
}

struct Context<'a, C> {
    db: &'a C,
    session: &'a Session,
    sde: &'a Arc<Sde>,
}

