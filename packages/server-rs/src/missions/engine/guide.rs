//! The instructions of a Mission, kept in the conversation of its coordinator while it runs.
use std::{sync::Arc, time::Duration};

use axum::http::Method;
use codenomad_missions::{Running, instructions};
use serde_json::json;

use super::{Engine, link, stop::send};
use crate::{Shared, host::log_file, opencode_wire::Endpoint};

const TIMEOUT: Duration = Duration::from_secs(10);

pub(super) fn path(session: &str) -> String {
    format!("/api/experimental/session/{session}/instructions/entries/{}", link::NAME)
}

impl Engine {
    /// Gives the agent its instructions, again when the user changed the Mission. OpenCode tells it what changed.
    pub(super) async fn guide(
        &mut self,
        app: &Shared,
        endpoint: &Arc<Endpoint>,
        run: &Running,
        session: &str,
    ) -> Result<(), String> {
        let id = run.mission.clone();
        let text = self.record(move |store| Ok(instructions(&store.mission(&id)?))).await?;
        if self.guides.get(session) == Some(&text) {
            return Ok(());
        }
        // Recorded first: whatever happens next, they are removed at the end.
        let pass = run.pass.clone();
        self.record(move |store| store.guided(&pass)).await?;
        let put = app
            .native
            .request_at(endpoint, Method::PUT, &path(session))
            .json(&json!({ "value": text }))
            .timeout(TIMEOUT)
            .send();
        let response = tokio::select! {
            biased;
            _ = self.principal.0.cancelled() => return Err("the server is stopping".to_owned()),
            response = put => response.map_err(|_| "OpenCode did not take its instructions".to_owned())?,
        };
        if !response.status().is_success() {
            return Err(format!("OpenCode answered HTTP {} to its instructions", response.status().as_u16()));
        }
        self.guides.insert(session.to_owned(), text);
        Ok(())
    }

    /// Removes them from the conversations whose Mission ended. One that fails is tried again at the next tick.
    pub(super) async fn retire_guides(&mut self, app: &Shared, endpoint: &Arc<Endpoint>) {
        let stale = match self.record(|store| store.stale_guides()).await {
            Ok(stale) => stale,
            Err(err) => return log_file::warn("missions", &err),
        };
        for (pass, session) in stale {
            if self.principal.live().is_err() {
                return;
            }
            self.guides.remove(&session);
            if send(app, endpoint, Method::DELETE, &path(&session)).await.is_ok()
                && let Err(err) = self.record(move |store| store.unguided(&pass)).await
            {
                log_file::warn("missions", &err);
            }
        }
    }
}
