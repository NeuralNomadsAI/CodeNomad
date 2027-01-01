use super::{LifecycleTarget, directory::panel_id};
use crate::{
    backend::{Backend, read_json_limited},
    history::valid_id,
};
use serde_json::json;
use std::time::Duration;

const MAX_REVISION: u64 = (1 << 53) - 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryOutcome {
    Admitted(u64),
    Busy,
    UnknownActivity,
    Conflict,
    AlreadyMember,
    Unconfirmed,
}

impl Backend {
    /// Recovers the coordinator. The backend derives the native message ID from
    /// the mission and expected revision, so an explicit retry keeps both.
    pub async fn recover_mission(
        &self,
        mission: &LifecycleTarget,
        expected_revision: u64,
    ) -> RecoveryOutcome {
        let body = json!({"expectedRevision":expected_revision,"target":"coordinator"});
        if !valid_id(&self.workspace)
            || !panel_id(&mission.mission)
            || !crate::within_utf16_units(&mission.mission, 100)
            || !(1..=MAX_REVISION).contains(&expected_revision)
        {
            return RecoveryOutcome::Conflict;
        }
        let Ok(url) = reqwest::Url::parse(&self.base).and_then(|base| base.join("api/workspaces/"))
        else {
            return RecoveryOutcome::Conflict;
        };
        let mut url = url;
        let Ok(mut path) = url.path_segments_mut() else {
            return RecoveryOutcome::Conflict;
        };
        path.pop_if_empty()
            .extend([&self.workspace, "missions", &mission.mission, "recover"]);
        drop(path);
        let Ok(response) = self
            .client
            .post(url)
            .timeout(Duration::from_secs(90))
            .json(&body)
            .send()
            .await
        else {
            return RecoveryOutcome::Unconfirmed;
        };
        let status = response.status();
        let Ok(body) = read_json_limited(response, 4 * 1024 * 1024).await else {
            return RecoveryOutcome::Unconfirmed;
        };
        if status.is_success() {
            let map = &body["mission"];
            if body["admitted"] == true
                && mission.matches(map)
                && let Some(revision) = map["revision"].as_u64()
                && (expected_revision..=MAX_REVISION).contains(&revision)
            {
                return RecoveryOutcome::Admitted(revision);
            }
            return RecoveryOutcome::Unconfirmed;
        }
        match body["code"].as_str() {
            Some("recovery-busy") => RecoveryOutcome::Busy,
            Some("recovery-unknown") => RecoveryOutcome::UnknownActivity,
            Some("already-member") => RecoveryOutcome::AlreadyMember,
            Some(
                "recovery-conflict"
                | "revision-conflict"
                | "mission-not-running"
                | "control-pending"
                | "mission-not-found"
                | "foreign-session",
            ) => RecoveryOutcome::Conflict,
            _ => RecoveryOutcome::Unconfirmed,
        }
    }
}
