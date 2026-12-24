//! Ports of `memory/model.test.ts`, `memory/store.integration.ts`,
//! `memory/rules.integration.ts`, `memory/lock.integration.ts`,
//! `memory/project-identity.integration.ts` and `session-memory-context.test.ts`
//! cases that do not need a running daemon; expected values come from the reference
//! (`yaml` 2.9.1 output recorded in `memory-cases.json` where generated).

use super::model::{self, Entry, Scope};
use super::{routes, rules, yaml};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

mod contracts;
mod diagnosis;
mod perf;
mod remote_and_detach;
mod replays;
mod store_and_locks;
mod tool;

fn entry(id: &str, title: &str, text: &str) -> Entry {
    Entry {
        id: id.into(),
        title: title.into(),
        kind: "fact".into(),
        text: text.into(),
        created_at: "2026-01-01T00:00:00Z".into(),
        updated_at: "2026-01-01T00:00:00.000Z".into(),
        session_id: "ses_example".into(),
    }
}
/// The rule decision at a fixed instant for a fixed new session.
fn decide(scope: Scope, entries: &[Entry], content: Value, edit: Option<&str>) -> model::Result<Entry> {
    rules::decide(scope, entries, &content, "ses_new", edit, "2026-02-02T00:00:00.000Z")
}
fn temp(name: &str) -> PathBuf {
    crate::shared::test_dir(&format!("memory-{name}"))
}

fn memory_app(base: &Path, native: crate::opencode::Native) -> crate::Shared {
    let config_path = base.join("config.yaml");
    fs::write(&config_path, "server:\n  memoryEnabled: true\n").unwrap();
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: std::time::Duration::from_secs(60),
        absolute: std::time::Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings =
        crate::settings::Settings::new(crate::settings::document::Location::resolve(config_path.to_str().unwrap()));
    std::sync::Arc::new(crate::App::new(
        auth,
        0,
        base.to_path_buf(),
        base.to_path_buf(),
        false,
        settings,
        json!({}),
        native,
        PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ))
}

fn open_memory_project(app: &crate::App, path: PathBuf) {
    app.inner.lock().unwrap().workspaces.push(crate::Workspace {
        id: uuid::Uuid::new_v4(),
        request_id: None,
        path,
        name: None,
        status: "ready",
        proxy_path: String::new(),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: crate::now(),
        updated_at: crate::now(),
        location: Value::Null,
        temporary: None,
    });
}

async fn wait_for_memory_lock_candidate(base: &Path) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let waiting = fs::read_dir(base)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_str().is_some_and(|n| n.starts_with("memory.lock.")));
        if waiting {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "operation must queue for the memory lock");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}
