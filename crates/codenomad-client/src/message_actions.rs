use crate::{
    backend::{Backend, read_json_limited},
    history::{Result, valid_id},
};
use serde_json::Value;
use std::time::Duration;

mod cleanup;
mod fork;
mod prune;
mod response;
mod session_ops;
mod session_prune;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub use cleanup::{CleanupOutcome, CleanupPlan, CleanupSelection};
pub use prune::{PrunePartIdentity, PrunePartTarget, PrunePreview};
pub use session_prune::{SessionPruneCandidate, SessionPrunePlan};

const DEADLINE: Duration = Duration::from_secs(15);
const COMPACT_DEADLINE: Duration = Duration::from_secs(60);
const RECORD_LIMIT: usize = 256 * 1024;
const LIST_LIMIT: usize = 24 * 1024 * 1024;

#[derive(Debug)]
pub struct PruneBlocked(pub String);

impl std::fmt::Display for PruneBlocked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PruneBlocked {}

#[derive(Debug)]
pub struct PruneUnavailable;

impl std::fmt::Display for PruneUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("session pruning is unavailable")
    }
}

impl std::error::Error for PruneUnavailable {}

fn prune_response(response: reqwest::Response) -> Result<reqwest::Response> {
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(PruneUnavailable.into());
    }
    Ok(response.error_for_status()?)
}

impl Backend {
    fn action_session(&self) -> Result<String> {
        if !valid_id(&self.workspace) || !valid_id(&self.session) {
            return Err("invalid session action scope".into());
        }
        Ok(format!(
            "{}workspaces/{}/instance/api/session/{}",
            self.base, self.workspace, self.session
        ))
    }
}

fn revision(value: &Value) -> Option<&str> {
    value["revision"].as_str().filter(|rev| {
        rev.len() == 64
            && rev
                .bytes()
                .all(|ch| ch.is_ascii_digit() || (b'a'..=b'f').contains(&ch))
    })
}
