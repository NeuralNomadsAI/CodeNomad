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

use super::{history, permission_mode};
use crate::{
    Shared, Workspace,
    opencode::{self, Endpoint},
};

const ANSWER_BYTES: usize = 16 * 1024 * 1024;
const CREATE_TIMEOUT: Duration = Duration::from_secs(15);

/// Held from the lookup to the end of the creation, so two windows asking at once get one.
static CREATING: LazyLock<Arc<Mutex<()>>> = LazyLock::new(Arc::default);

/// `mode` is `lookup`, `open` or `new`, and `location` is OpenCode's own names of `workspace`'s
/// directory and project. Any doubt answers `unknown`.
pub(crate) async fn images_conversation(
    app: &Shared,
    endpoint: &Arc<Endpoint>,
    workspace: &Workspace,
    location: &(String, String),
    mode: &str,
    permissions: Option<Value>,
    deadline: Instant,
) -> Value {
    let (directory, project) = location;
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
        if let Some(permissions) = &permissions {
            body["permissions"] = permissions.clone();
        }
        let request = app.native.request_at(endpoint, Method::POST, "/api/session");
        let request = request.timeout(CREATE_TIMEOUT).json(&body);
        let (app, endpoint, workspace) = (app.clone(), endpoint.clone(), workspace.clone());
        let (directory, project) = (directory.clone(), project.clone());
        // Its own task: a caller that gives up must neither let the next one search before this one
        // exists nor leave a Supervised one without its ownership record.
        let created = tokio::spawn(async move {
            let _held = held;
            // The lock and the reads can take seconds.
            if !app.workspace_current(&workspace) || !app.native.current(&endpoint) {
                return Err(());
            }
            let response = request.send().await.map_err(|_| ())?;
            if response.status() != Status::OK {
                return Err(());
            }
            let created = opencode::read_json(response, ANSWER_BYTES).await?;
            let id = created["data"]["id"].as_str().filter(|id| opencode::valid_id(id)).ok_or(())?;
            if let Some(block) = permissions {
                let current = || app.workspace_current(&workspace);
                permission_mode::confirm_root(&app, &endpoint, &directory, &project, id, &block, false, current)
                    .await
                    .map_err(|_| ())?;
            }
            Ok::<_, ()>(json!({ "status": "found", "sessionID": id, "created": true }))
        });
        created.await.map_err(|_| ())?
    };
    answer.await.unwrap_or_else(|()| json!({ "status": "unknown" }))
}
