//! Regression tests for worktree mutation concurrency, `same_destination`, and rollback safety.
use crate::{App, Workspace};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

#[path = "rollback_and_race_tests/concurrency.rs"]
mod concurrency;
#[path = "rollback_and_race_tests/rollback_guards.rs"]
mod rollback_guards;
#[path = "rollback_and_race_tests/same_destination.rs"]
mod same_destination;

async fn run_git(dir: &Path, args: &[&str]) {
    let out = crate::git::command(dir, args).output().await.unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn make_app(dir: &Path, root: &Path, addr: std::net::SocketAddr, project_id: &str) -> (Arc<App>, Uuid, Workspace) {
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
        dir.join("config.yaml").to_str().unwrap(),
    ));
    let dir_canon = dunce::canonicalize(dir).unwrap();
    let app = Arc::new(App::new(
        auth,
        0,
        dir.to_path_buf(),
        dir_canon,
        false,
        settings,
        Value::Null,
        crate::opencode::Native::test_connection(addr),
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ));
    let ws_id = Uuid::new_v4();
    let ws = Workspace {
        id: ws_id,
        request_id: None,
        path: root.to_path_buf(),
        name: None,
        status: "ready",
        proxy_path: format!("/workspaces/{ws_id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({
            "directory": root,
            "project": {"id": project_id, "directory": root, "canonical": root}
        }),
        temporary: None,
    };
    app.inner.lock().unwrap().workspaces.push(ws.clone());
    (app, ws_id, ws)
}

fn session_row(id: &str, project_id: &str, parent: Option<&str>, dir: &str) -> Value {
    let mut row = json!({
        "id": id,
        "projectID": project_id,
        "location": { "directory": dir },
    });
    if let Some(parent_id) = parent {
        row["parentID"] = json!(parent_id);
    }
    row
}

fn cascade_move(rows: &mut [Value], id: &str, target_dir: &str) {
    let Some(prev_dir) =
        rows.iter().find(|s| s["id"] == id).and_then(|s| s["location"]["directory"].as_str()).map(str::to_owned)
    else {
        return;
    };
    let mut moving = HashSet::from([id.to_owned()]);
    loop {
        let mut grew = false;
        for row in rows.iter() {
            let rid = row["id"].as_str().unwrap();
            if !moving.contains(rid)
                && row["location"]["directory"].as_str() == Some(prev_dir.as_str())
                && row["parentID"].as_str().is_some_and(|p| moving.contains(p))
            {
                moving.insert(rid.to_owned());
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    for row in rows.iter_mut() {
        if row["id"].as_str().is_some_and(|rid| moving.contains(rid)) {
            row["location"]["directory"] = json!(target_dir);
        }
    }
}

fn touch_git_config(repo_root: &Path) {
    let config = repo_root.join(".git").join("config");
    let mut content = std::fs::read_to_string(&config).unwrap();
    content.push_str("\n# touched-by-regression-test\n");
    std::fs::write(&config, content).unwrap();
}
