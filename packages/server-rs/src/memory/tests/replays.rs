use super::{entry, memory_app, open_memory_project, temp, wait_for_memory_lock_candidate};
use crate::events::Next;
use crate::memory::{
    git::MemoryGit,
    lock,
    model::{self, Code, Entry},
    routes, service,
    store::{Mutation, Namespace, Store, ordered_json},
    yaml,
};
use axum::{Json, Router, http::StatusCode, routing::get};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

const FILE: &str = "global/note.md";

async fn seeded_store(base: &Path, text: &str) -> (Store, Entry) {
    let store = Store::new(base);
    let saved = entry("note", "Note", text);
    let seed = saved.clone();
    store.mutate(&Namespace::Global, None, move |_| async move { Ok(Mutation::Save(seed, ())) }).await.unwrap();
    (store, saved)
}

async fn replace_committed_blob(store: &Store, content: impl AsRef<[u8]>) {
    fs::write(store.directory.join(FILE), content).unwrap();
    let git = MemoryGit { directory: store.directory.clone() };
    git.commit(FILE, &uuid::Uuid::new_v4().to_string()).await.unwrap();
}

#[tokio::test]
async fn malformed_committed_utf8_does_not_match_a_literal_replacement_character() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("replay-utf8");
    let (store, saved) = seeded_store(&base, "Literal \u{fffd}").await;
    let text = yaml::encode_entry(&saved).unwrap();
    let mut invalid = text.strip_suffix('\u{fffd}').unwrap().as_bytes().to_vec();
    invalid.push(0xff);
    replace_committed_blob(&store, invalid).await;
    fs::write(store.directory.join(FILE), text).unwrap();

    assert!(!store.is_committed(&Namespace::Global, &saved).await.unwrap());
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn committed_bom_matches_the_working_copy_entry() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("replay-bom");
    let (store, saved) = seeded_store(&base, "Saved").await;
    replace_committed_blob(&store, format!("\u{feff}{}", yaml::encode_entry(&saved).unwrap())).await;

    assert_eq!(store.list(&Namespace::Global, None).await.unwrap(), [saved.clone()]);
    assert!(store.is_committed(&Namespace::Global, &saved).await.unwrap());
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn replay_requires_an_independent_memory_repository() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("replay-layout");
    let (store, saved) = seeded_store(&base, "Saved").await;
    // Redirect Git's common directory to itself: the blob is still readable.
    fs::write(store.directory.join(".git").join("commondir"), ".\n").unwrap();

    assert_eq!(store.is_committed(&Namespace::Global, &saved).await.unwrap_err().code, Code::Conflict);
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn replay_requires_the_exact_branch_even_when_a_tag_contains_the_entry() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("replay-tag");
    let (store, saved) = seeded_store(&base, "Saved").await;
    let git = MemoryGit { directory: store.directory.clone() };
    // HEAD still names the unborn branch, but Git's revision lookup can find this tag.
    git.run(&["tag", "refs/heads/main", "HEAD"], None).await.unwrap();
    git.run(&["update-ref", "-d", "refs/heads/main"], None).await.unwrap();

    assert!(!store.is_committed(&Namespace::Global, &saved).await.unwrap());
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn replay_rejects_a_committed_symlink_with_matching_blob_bytes() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("replay-symlink");
    let (store, saved) = seeded_store(&base, "Saved").await;
    let git = MemoryGit { directory: store.directory.clone() };
    let blob = git.run(&["rev-parse", &format!("HEAD:{FILE}")], None).await.unwrap();
    git.run(&["update-index", "--cacheinfo", &format!("120000,{},{FILE}", blob.trim())], None).await.unwrap();
    git.run(&["commit", "-m", "Record a symlink mode"], None).await.unwrap();

    assert!(!store.is_committed(&Namespace::Global, &saved).await.unwrap());
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn replay_rejects_an_oversized_committed_blob() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("replay-oversized");
    let (store, saved) = seeded_store(&base, "Saved").await;
    let regular = yaml::encode_entry(&saved).unwrap();
    let oversized = format!("---\n# {}\n{}", "x".repeat(16_384), regular.strip_prefix("---\n").unwrap());
    assert_eq!(yaml::decode_entry(&oversized).unwrap(), saved, "header comments leave the parsed entry unchanged");
    replace_committed_blob(&store, oversized).await;
    fs::write(store.directory.join(FILE), regular).unwrap();

    assert!(!store.is_committed(&Namespace::Global, &saved).await.unwrap());
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn recovery_invalidates_memory_even_when_the_queued_retry_conflicts() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("replay-recovery");
    let app = memory_app(&base, crate::opencode::Native::connect("unused-memory-stub").unwrap());
    let (store, original) = seeded_store(&base, "Original").await;
    let mut pending = original.clone();
    pending.text = "Recovered".into();
    let journal = store.directory.join(".transaction.json");
    fs::write(
        &journal,
        ordered_json(&[
            ("version", json!(1)),
            ("id", json!(uuid::Uuid::new_v4().to_string())),
            ("file", json!(FILE)),
            ("content", json!(yaml::encode_entry(&pending).unwrap())),
        ]),
    )
    .unwrap();
    let events = app.events.subscribe();
    let save = json!({"action":"save","scope":"global","id":original.id,"revision":model::revision(&original),
        "content":{"title":pending.title,"type":pending.kind,"text":pending.text}});

    let mut conflicting_retry = save.clone();
    conflicting_retry["content"]["text"] = json!("An older desired state");
    assert_eq!(
        service::execute_ui(&app, &conflicting_retry, None, false, None).await.unwrap_err().code,
        Code::Conflict
    );
    assert!(!journal.exists());
    assert!(matches!(app.events.pop(&events), Next::Frame(frame) if frame == r#"{"type":"memory.changed"}"#));

    let receipt = service::execute_ui(&app, &save, None, false, None).await.unwrap();
    assert_eq!(receipt["revision"], model::revision(&pending));
    assert!(matches!(app.events.pop(&events), Next::Empty), "a pure replay has no invalidation");
    let _ = fs::remove_dir_all(&base);
}

#[tokio::test]
async fn queued_project_save_rechecks_session_location_inside_the_lock() {
    let _git = crate::git::test_git_serial().await;
    let base = temp("queued-save-owner");
    let root = dunce::canonicalize(&base).unwrap();
    let old = root.join("old");
    let new = root.join("new");
    fs::create_dir(&old).unwrap();
    fs::create_dir(&new).unwrap();
    let location = Arc::new(Mutex::new(old.clone()));
    let upstream = Router::new().route(
        "/api/session/ses_queued",
        get({
            let location = location.clone();
            move || {
                let directory: PathBuf = location.lock().unwrap().clone();
                async move { Json(json!({"data":{"id":"ses_queued","location":{"directory":directory}}})) }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app = memory_app(&base, crate::opencode::Native::test_connection(listener.local_addr().unwrap()));
    let upstream = tokio::spawn(async { axum::serve(listener, upstream).await.unwrap() });
    open_memory_project(&app, old);
    open_memory_project(&app, new.clone());

    let store = Store::new(&base);
    let held = lock::acquire(&store.directory, None).await.unwrap();
    let save = tokio::spawn(async move {
        let command = json!({"action":"save","scope":"project",
            "content":{"title":"Queued","type":"fact","text":"Never published."}});
        routes::bridge(&app, "memory-input", "ses_queued", Some(command)).await
    });
    wait_for_memory_lock_candidate(&base).await;
    *location.lock().unwrap() = new;
    held.release().await.unwrap();

    assert_eq!(save.await.unwrap().unwrap_err().0, StatusCode::CONFLICT);
    assert!(!store.directory.join(".git").join("refs").join("heads").join("main").exists());
    assert!(!store.directory.join("projects").exists());
    upstream.abort();
    let _ = fs::remove_dir_all(&base);
}
