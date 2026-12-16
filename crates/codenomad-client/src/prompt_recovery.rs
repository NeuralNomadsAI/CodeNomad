use crate::{
    backend::{Backend, read_json_limited},
    history::valid_id,
    runtime,
};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftCheck {
    MissingWhileIdle,
    Running,
    Found,
    Failed,
}

impl Backend {
    pub async fn check_prompt_draft(&self, id: &str) -> DraftCheck {
        if ![self.workspace.as_str(), self.session.as_str(), id]
            .into_iter()
            .all(valid_id)
        {
            return DraftCheck::Failed;
        }
        runtime::timeout(Duration::from_secs(15), async {
            if self.client.has_unattested_stream_drop() {
                self.attest_server().await.ok()?;
            }
            let fence = self.history_fence();
            if !fence.placement_current() {
                return None;
            }
            let result = check(self, id).await?;
            fence.is_current().then_some(result)
        })
        .await
        .flatten()
        .unwrap_or(DraftCheck::Failed)
    }
}

async fn check(backend: &Backend, id: &str) -> Option<DraftCheck> {
    let response = backend
        .client
        .get(format!(
            "{}workspaces/{}/instance/api/session/{}/message/{id}",
            backend.base, backend.workspace, backend.session,
        ))
        .send()
        .await
        .ok()?;
    if response.status().as_u16() == 200 {
        // The exact route can return the original prompt's attachments inline.
        let body = read_json_limited(response, 2 * crate::prompt::MAX_BODY_BYTES)
            .await
            .ok()?;
        let row = body.get("data").unwrap_or(&body);
        return (row["type"] == "user" && row["id"] == id).then_some(DraftCheck::Found);
    }
    if response.status().as_u16() != 404 {
        return None;
    }
    let error = read_json_limited(response, 4096).await.ok()?;
    if error["_tag"] != "MessageNotFoundError"
        || error["sessionID"] != backend.session
        || error["messageID"] != id
    {
        return None;
    }

    // Read activity last so work that started during the message lookup is visible.
    let session = backend.read_activity_session(true).await.ok()?;
    let location = &session["location"];
    if session["id"] != backend.session
        || location.get("workspaceID").is_some()
        || backend
            .session_directory
            .as_deref()
            .is_some_and(|directory| {
                !location["directory"]
                    .as_str()
                    .is_some_and(|current| crate::server_path::same(directory, current))
            })
    {
        return None;
    }
    let time = &session["time"];
    let idle = time["idle"].as_u64();
    if !time["idle"].is_null() && idle.is_none() {
        return None;
    }
    match time["busy"].as_u64() {
        Some(busy) if idle.is_none_or(|idle| idle < busy) => Some(DraftCheck::Running),
        Some(_) => Some(DraftCheck::MissingWhileIdle),
        None if time["busy"].is_null() && time["created"].as_u64().is_some() => {
            Some(DraftCheck::MissingWhileIdle)
        }
        None => None,
    }
}
