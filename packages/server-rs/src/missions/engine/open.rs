//! The conversation of a coordinator, created for the first launch of its Mission.
use std::{sync::Arc, time::Duration};

use axum::http::{Method, StatusCode as Status, header};
use codenomad_missions::{Running, session_id};
use serde_json::json;

use super::{Engine, link, manage, observe};
use crate::{
    Shared,
    opencode_wire::{self, Endpoint},
    worktrees::{fence, ownership},
};

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BYTES: usize = 1024 * 1024;

impl Engine {
    /// A Mission goes on without a window: the server opens its project when it is closed.
    pub(super) async fn open_project(&self, app: &Shared, mission: &str, place: Option<&str>) -> Result<(), String> {
        let id = mission.to_owned();
        let project = self.record(move |store| store.mission(&id)).await?.directory;
        // Opening it again would not help a conversation that left it.
        for place in place.into_iter().chain([project.as_str()]) {
            if ownership::resolve_session_ownership(app, place).await.is_some() {
                return Ok(());
            }
        }
        crate::workspaces::open(app, &project).await.map_err(|err| format!("its project does not open: {err}"))
    }

    /// Creates the conversation under an ID derived from the pass: after a lost answer or a crash, OpenCode returns
    /// the same one.
    pub(super) async fn open_conversation(
        &self,
        app: &Shared,
        endpoint: &Arc<Endpoint>,
        run: &Running,
    ) -> Result<String, String> {
        let id = run.mission.clone();
        let mission = self.record(move |store| store.mission(&id)).await?;
        // Like a subagent, a sub-Mission starts where its parent works now.
        let parent = mission.parent.clone();
        let parent = self
            .record(move |store| parent.map(|id| store.mission(&id)).transpose())
            .await?
            .and_then(|parent| parent.session);
        let directory = match parent {
            Some(parent) => observe::directory(app, endpoint, &self.principal.0, &parent).await.ok(),
            None => None,
        };
        let directory = directory.unwrap_or(mission.directory);
        self.open_project(app, &run.mission, Some(&directory)).await?;
        let (_, owned) = ownership::resolve_session_ownership(app, &directory)
            .await
            .ok_or_else(|| "its project is not open".to_owned())?;
        let _fence = fence::admit(&[fence::identity(&owned.checkout)])
            .map_err(|(_, body)| body["error"].as_str().unwrap_or("its worktree is being deleted").to_owned())?;
        // A deletion that ended just before, or one about to begin, is not in the fence.
        if fence::is_deleting_root(&fence::identity(&owned.checkout))
            || !tokio::fs::try_exists(&owned.directory).await.unwrap_or(false)
        {
            return Err("its folder was deleted".to_owned());
        }
        let session = session_id(&run.pass);
        let mut body = json!(mission.profiles.coordinator);
        body["id"] = json!(session);
        body["title"] = json!(mission.title);
        body["location"] = json!({ "directory": directory });
        // Each tool by its name: subagents inherit these, and a pattern would also open tools of the user.
        let tools = manage::all_tools();
        let names = tools.as_array().into_iter().flatten().filter_map(|tool| tool["name"].as_str());
        body["permissions"] = std::iter::once("execute".to_owned())
            .chain(names.map(|name| format!("{}_{name}", link::NAME)))
            .map(|action| json!({ "action": action, "resource": "*", "effect": "allow" }))
            .collect();
        let send = app
            .native
            .request_at(endpoint, Method::POST, "/api/session")
            .header(header::CONTENT_TYPE, "application/json")
            .json(&body)
            .timeout(TIMEOUT)
            .send();
        let response = tokio::select! {
            biased;
            _ = self.principal.0.cancelled() => return Err("the server is stopping".to_owned()),
            response = send => response.map_err(|_| "OpenCode did not create its conversation".to_owned())?,
        };
        if response.status() != Status::OK {
            return Err(format!("OpenCode answered HTTP {} when creating its conversation", response.status().as_u16()));
        }
        let created = opencode_wire::read_json(response, MAX_BYTES)
            .await
            .map_err(|_| "OpenCode gave an unexpected answer when creating its conversation".to_owned())?;
        if created["data"]["id"] != session {
            return Err("OpenCode created another conversation than the one asked".to_owned());
        }
        let (pass, saved) = (run.pass.clone(), session.clone());
        self.record(move |store| store.give_session(&pass, &saved)).await?;
        Ok(session)
    }
}
