//! Admission of the session's own directory: identity, proofs and placement.
use axum::http::StatusCode as Status;

use super::super::guards::{foreign, same_directory};
use super::Admission;
use crate::{Error, error};

/// The directory a prompt or instruction entry says it was composed for.
pub(super) fn bound_directory(cx: Admission<'_>, native_directory: Option<&str>) -> Result<Option<String>, Error> {
    let Admission { app, workspace, head, send_input, instruction_entry, .. } = cx;
    Ok(if send_input || instruction_entry {
        let mut values = head.headers.get_all("x-codenomad-session-directory").iter();
        if let Some(raw_bound) = values.next() {
            if values.next().is_some() {
                return Err(error(Status::BAD_REQUEST, "Invalid session directory header"));
            }
            let bound = raw_bound
                .to_str()
                .ok()
                .filter(|v| v.len() <= 16_384)
                .and_then(crate::shared::decode_component)
                .ok_or_else(|| error(Status::BAD_REQUEST, "Invalid session directory header"))?;
            let matches_native =
                native_directory.is_some_and(|native| same_directory(&app.scope, &workspace.path, native, &bound));
            if !matches_native {
                return Err(foreign());
            }
            Some(bound)
        } else {
            None
        }
    } else {
        None
    })
}
