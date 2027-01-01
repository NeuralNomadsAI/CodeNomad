//! Limits and failures shared by the Mission reads.
use crate::history::Result;
use std::time::Duration;

pub(super) const TRANSFERS: usize = 64 * 1024 * 1024;
pub(super) const DEADLINE: Duration = Duration::from_secs(30);
pub(super) const JS_MAX: u64 = (1 << 53) - 1;

#[derive(Debug)]
pub struct DirectoryChanged;

/// Detects an HTTP 401 returned by Mission reads on both native and WebAssembly targets.
pub fn is_auth_expired(error: &crate::history::Error) -> bool {
    error
        .downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        == Some(reqwest::StatusCode::UNAUTHORIZED)
}

/// The request failed before any connection to the server, so the server never received it.
pub fn never_sent(error: &crate::history::Error) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        error
            .downcast_ref::<reqwest::Error>()
            .is_some_and(reqwest::Error::is_connect)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = error;
        false
    }
}

impl std::fmt::Display for DirectoryChanged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mission directory changed")
    }
}

impl std::error::Error for DirectoryChanged {}

/// The server predates `missions/v3/summaries`: only updating it brings the Missions back.
#[derive(Debug)]
pub struct ServerOutdated;

impl std::fmt::Display for ServerOutdated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Server without the Mission list")
    }
}

impl std::error::Error for ServerOutdated {}

/// The server cannot answer for the Missions for now, for the reason it gives.
#[derive(Clone, Debug)]
pub struct Held {
    /// An older CodeNomad still runs beside the server: closing it ends the wait.
    pub older: bool,
    pub reason: String,
}

impl std::fmt::Display for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.reason)
    }
}

impl std::error::Error for Held {}

pub(super) fn invalid<T>() -> Result<T> {
    Err("invalid Mission directory page".into())
}

pub(super) fn digest_id(digest: &str) -> bool {
    digest.len() == 43
        && digest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

pub(super) fn panel_id(id: &str) -> bool {
    !id.is_empty() && crate::within_utf16_units(id, 240)
}
