//! Admission on the HTTPS listener: a paired device's cookie bound to its connection, the reviewed
//! route catalog and CORS.
#[path = "remote_admin.rs"]
mod admin;
mod gate;
mod policy;

#[cfg(test)]
#[path = "remote_tests.rs"]
mod remote_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
pub(super) use crate::auth_types::catalog;
pub(crate) use crate::auth_types::{BrowserDevice, DeviceAdmission, MemoryOptInRequired, in_catalog};
pub(crate) use admin::{ServerAdmin, is_server_admin_route, strip_server_admin_meta};
pub use gate::admit;
pub(super) use policy::cors;
pub(crate) use policy::{direct_sidecars_allowed, is_no_store_account_path};

#[cfg(test)]
use crate::{Shared, auth::Principal, auth::devices, auth::tls};
#[cfg(test)]
use policy::server_memory_allowed;
