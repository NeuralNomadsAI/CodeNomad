//! Admission on the HTTPS listener: a paired device's cookie bound to its connection, the reviewed
//! route catalog and CORS.
#[path = "remote_admin.rs"]
mod admin;
mod catalog;
mod gate;
mod policy;

#[cfg(test)]
#[path = "remote_tests.rs"]
mod remote_tests;
#[cfg(test)]
mod tests;

pub(crate) use crate::auth_types::{BrowserDevice, MemoryOptInRequired};
pub(crate) use admin::{ServerAdmin, is_server_admin_route, strip_server_admin_meta};
pub(crate) use catalog::in_catalog;
pub use gate::admit;
pub(super) use policy::cors;
pub(crate) use policy::{direct_sidecars_allowed, is_no_store_account_path};

#[cfg(test)]
use crate::{Shared, auth::Principal, auth::devices, auth::tls};
#[cfg(test)]
use policy::server_memory_allowed;

/// Per-device preview logout epoch captured at remote middleware admission time so a concurrent
/// `POST /api/auth/logout` between admission and preview creation still fences publication.
#[derive(Clone, Copy)]
pub(crate) struct DeviceAdmission {
    pub id: uuid::Uuid,
    pub logout_epoch: u64,
}
