//! Admission on the HTTPS listener: a paired device's cookie bound to its connection, the
//! routes it reaches and CORS.
mod gate;
mod policy;

#[cfg(test)]
#[path = "remote_tests.rs"]
mod remote_tests;
#[cfg(test)]
mod tests;

pub(crate) use crate::auth_types::{BrowserDevice, DeviceAdmission};
pub use gate::admit;
pub(super) use policy::cors;
pub(crate) use policy::{direct_sidecars_allowed, is_no_store_account_path};

#[cfg(test)]
use crate::{Shared, auth::Principal, auth::devices, auth::tls};
