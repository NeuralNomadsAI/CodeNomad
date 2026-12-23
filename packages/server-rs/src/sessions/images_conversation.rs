//! The location's Images conversation (`dev-docs/SESSION_PRUNING_RPC.md#images-conversation`): the
//! newest unarchived root session marked `codenomad.companion: design`, found in the database and
//! created through OpenCode's session API.
use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

use axum::http::{Method, StatusCode as Status};
use serde_json::{Value, json};
use tokio::{sync::Mutex, time::Instant};

use super::history;
use crate::{
    App,
    opencode::{self, Endpoint},
};

const ANSWER_BYTES: usize = 16 * 1024 * 1024;
const CREATE_TIMEOUT: Duration = Duration::from_secs(15);

/// Held from the lookup to the end of the creation, so two windows asking at once get one.
static CREATING: LazyLock<Arc<Mutex<()>>> = LazyLock::new(Arc::default);

/// `mode` is `lookup`, `open` or `new`, and `directory` and `project` are OpenCode's own names of
/// the location. Any doubt leaves the conversation `unknown` and creates nothing.
pub(crate) async fn images_conversation(
    app: &App,
    endpoint: &Arc<Endpoint>,
    directory: &str,
    project: &str,
    mode: &str,
    permissions: Option<Value>,
    deadline: Instant,
) -> Value {
    let answer = async {
        let lookup =
            async || history::native_images_conversation(app, endpoint, directory, project, deadline).await.ok_or(());
        if mode == "lookup" {
            return lookup().await;
        }
        let held = tokio::time::timeout_at(deadline, CREATING.clone().lock_owned()).await.map_err(|_| ())?;
        // `new` reads too: a database that cannot be read creates nothing.
        let found = lookup().await?;
        if mode == "open" && found["status"] != "absent" {
            return Ok(found);
        }
        let mut body = json!({
            "title": "Design",
            "metadata": { "codenomad.companion": "design" },
            "location": { "directory": directory },
        });
        if let Some(permissions) = permissions {
            body["permissions"] = permissions;
        }
        let request = app.native.request_at(endpoint, Method::POST, "/api/session");
        let request = request.timeout(CREATE_TIMEOUT).json(&body);
        // Its own task: a caller that gives up must not let the next one search before this one exists.
        let created = tokio::spawn(async move {
            let _held = held;
            let response = request.send().await.map_err(|_| ())?;
            if response.status() != Status::OK {
                return Err(());
            }
            opencode::read_json(response, ANSWER_BYTES).await
        })
        .await
        .map_err(|_| ())??;
        let id = created["data"]["id"].as_str().filter(|id| opencode::valid_id(id)).ok_or(())?;
        Ok::<_, ()>(json!({ "status": "found", "sessionID": id, "created": true }))
    };
    answer.await.unwrap_or_else(|()| json!({ "status": "unknown" }))
}
