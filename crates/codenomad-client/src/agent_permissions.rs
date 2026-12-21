//! Streaming, zero-`Value` deserializer for `/session/{id}/permission` responses.
use crate::{agent_api::Permission, history::Result};
use serde::de::DeserializeSeed;
use serde_json::Value;

mod envelope;
mod fields;
mod metadata;
mod native_patch;
pub(crate) mod review_projection;
mod row;
mod stream;
#[cfg(test)]
mod tests;

use envelope::{PermissionListSeed, PermissionsSeed};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use stream::read_permissions_with_limits;
pub(crate) use stream::{read_detail, read_permissions};

// Hard wire ceiling for streaming native reads, independent of the retained queue budget.
const STREAM_MAX_BYTES: usize = 128 * 1024 * 1024;

pub(crate) fn truncate_utf8(value: &str, max_bytes: usize) -> (&str, bool) {
    if value.len() <= max_bytes {
        (value, false)
    } else {
        (&value[..value.floor_char_boundary(max_bytes)], true)
    }
}

#[derive(Default)]
pub struct PermissionList {
    pub rows: Vec<Permission>,
    /// Omitted requests may still be pending; only the returned rows are confirmed.
    pub truncated: bool,
}

impl IntoIterator for PermissionList {
    type Item = Permission;
    type IntoIter = std::vec::IntoIter<Permission>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows.into_iter()
    }
}

pub(crate) fn parse_value(value: &Value, session: &str) -> Result<Vec<Permission>> {
    PermissionsSeed {
        session: Some(session),
    }
    .deserialize(value)
    .map(|list| list.rows)
    .map_err(Into::into)
}

pub(crate) fn parse_external(value: &mut Value, active_session: &str) -> Result<PermissionList> {
    // The active queue has its own read and must not consume the external row or diff budgets.
    let rows = value.as_array_mut().ok_or("invalid pending permissions")?;
    rows.retain(|row| row["sessionID"] != active_session);
    PermissionListSeed { session: None }
        .deserialize(&*value)
        .map_err(Into::into)
}
