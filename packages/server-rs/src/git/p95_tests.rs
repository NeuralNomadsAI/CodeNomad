//! Integration tests for `git-discard` and `git-commit-amend`.

mod commit_and_amend;
mod discard_actions;
mod history_and_details;
mod stage_and_unstage;
mod status_and_preview;

use super::{TWO_MIB, status_read};
use crate::{App, Shared, Workspace, auth, files, opencode, settings};
use axum::{
    Json, Router,
    extract::{Path as Route, Query, Request, State},
    http::StatusCode as Status,
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

fn raw_git(dir: &Path, args: &[&str]) -> String {
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(dir).args(args);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    let out = cmd
        .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

#[cfg(unix)]
fn raw_git_with_stdin(dir: &Path, args: &[&str], stdin: &[u8]) -> String {
    let mut cmd = std::process::Command::new("git");
    cmd.current_dir(dir).args(args);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    let mut child = cmd
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write;
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

async fn fake_native(
    State(root): State<PathBuf>,
    Query(query): Query<std::collections::HashMap<String, String>>,
    req: Request,
) -> Response {
    match req.uri().path() {
        "/api/location" => Json(json!({
            "directory": query.get("location[directory]").map(Path::new).unwrap_or(&root),
            "project": {"id": "proj_git_p95", "directory": root, "canonical": root}
        }))
        .into_response(),
        "/api/worktree" => Json(json!([{"directory": root}])).into_response(),
        "/api/worktree/refresh" => Status::NO_CONTENT.into_response(),
        _ => Status::NOT_FOUND.into_response(),
    }
}

struct RepoFixture {
    dir: PathBuf,
    root: PathBuf,
    app: Shared,
    id: String,
    http: tokio::task::JoinHandle<()>,
}

impl Drop for RepoFixture {
    fn drop(&mut self) {
        self.http.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn setup_repo(label: &str) -> RepoFixture {
    let dir = crate::shared::test_dir(label);
    let repo = dir.join("repo");
    let empty_hooks = dir.join("empty-hooks");
    std::fs::create_dir_all(&repo).unwrap();
    std::fs::create_dir_all(&empty_hooks).unwrap();
    raw_git(&repo, &["init", "--quiet"]);
    raw_git(&repo, &["config", "user.name", "Fixture"]);
    raw_git(&repo, &["config", "user.email", "fixture@invalid"]);
    raw_git(&repo, &["config", "commit.gpgSign", "false"]);
    raw_git(&repo, &["config", "core.autocrlf", "false"]);
    raw_git(&repo, &["config", "core.hooksPath", empty_hooks.to_str().unwrap()]);
    let root = dunce::canonicalize(&repo).unwrap();

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let native = opencode::Native::test_connection(listener.local_addr().unwrap());
    let stub_root = root.clone();
    let http = tokio::spawn(async move {
        axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(stub_root)).await.unwrap();
    });

    let auth = auth::Auth::new(auth::Settings {
        username: "opencode".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings =
        settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
    let app = Arc::new(App::new(
        auth,
        0,
        dir.clone(),
        dir.clone(),
        false,
        settings,
        Value::Null,
        native,
        PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    ));
    let id = Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: root.clone(),
        name: None,
        status: "running",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({"directory": root}),
        temporary: None,
    });
    RepoFixture { dir, root, app, id: id.to_string(), http }
}

async fn git_server_status(f: &RepoFixture) -> Vec<Value> {
    let response =
        status_read::status_with_limits(f.app.clone(), f.id.clone(), "root".into(), true, TWO_MIB, 64).await.unwrap();
    serde_json::from_slice(&axum::body::to_bytes(response.into_body(), TWO_MIB).await.unwrap()).unwrap()
}

async fn git_server_preview(f: &RepoFixture, row: &Value, scope: &str) -> Value {
    let query = json!({"path":row["path"], "originalPath":row["originalPath"], "scope":scope});
    status_read::diff(
        State(f.app.clone()),
        Route((f.id.clone(), "root".into())),
        axum::extract::Query(serde_json::from_value(query).unwrap()),
    )
    .await
    .unwrap()
    .0
}

// commit() moves its work into a separate task, so key the pause by fixture directory.
static SNAPSHOT_PAUSE: std::sync::Mutex<Option<(PathBuf, Arc<crate::worktrees::fence_test_trace::Pause>)>> =
    std::sync::Mutex::new(None);

pub(super) async fn pause_after_snapshot(dir: &Path) {
    let pause = SNAPSHOT_PAUSE.lock().unwrap().take_if(|(path, _)| path.as_path() == dir);
    if let Some((_, pause)) = pause {
        pause.reached.add_permits(1);
        pause.release.acquire().await.unwrap().forget();
    }
}
