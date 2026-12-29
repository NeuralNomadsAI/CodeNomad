//! Writers of one conversation's instruction entries.
use std::{sync::Arc, time::Duration};

use axum::http::Method;
use tokio::sync::Notify;

use super::Harness;

const SESSION: &str = "ses_shell_owned";

fn sync(h: &Harness, memory_enabled: bool) -> tokio::task::JoinHandle<()> {
    let (app, endpoint) = (h.app.clone(), h.app.native.endpoint().unwrap());
    tokio::spawn(async move {
        crate::session_instructions::sync(&app, &endpoint, SESSION, memory_enabled, || async { true }).await
    })
}

#[tokio::test]
async fn a_change_during_a_write_never_runs_a_second_writer_beside_it() {
    let _git = crate::git::test_git_serial().await;
    let put = Method::PUT;
    let delete = Method::DELETE;
    // The same value twice is written again: the first one was written before the change.
    for (first, second, applied) in
        [(false, true, [&delete, &put]), (true, false, [&put, &delete]), (true, true, [&put, &put])]
    {
        let h = Harness::new("instruction-writers").await;
        std::fs::write(&h.app.settings.location.config, "server:\n  memoryEnabled: true\n").unwrap();
        let (entered, release) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let path = format!("/api/experimental/session/{SESSION}/instructions/entries/codenomad.memory");
        *h.native.stall_route.lock().unwrap() = Some((path, entered.clone(), release.clone()));
        let before = sync(&h, first);
        entered.notified().await;
        *h.native.stall_route.lock().unwrap() = None;
        h.app.instructions.invalidate();
        drop(h.app.instructions.client_write(SESSION));
        let after = sync(&h, second);
        tokio::time::sleep(Duration::from_millis(200)).await;
        release.notify_one();
        before.await.unwrap();
        after.await.unwrap();
        let writes = h.native.memory_writes.lock().unwrap();
        assert_eq!(writes.iter().collect::<Vec<_>>(), applied, "{first} then {second}");
    }
}

#[tokio::test]
async fn a_change_to_the_memory_entry_never_gives_the_guide_again() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("instruction-guide").await;
    std::fs::write(&h.app.settings.location.config, "server:\n  memoryEnabled: true\n").unwrap();
    h.app.automation_pins.attach_window_for_test();
    sync(&h, false).await.unwrap();
    // Memory is switched on, then a client writes its entry.
    h.app.instructions.invalidate();
    drop(h.app.instructions.client_write(SESSION));
    sync(&h, true).await.unwrap();
    assert_eq!(h.native.memory_writes.lock().unwrap().len(), 2, "the memory entry is written again");
    assert_eq!(h.native.guide_puts.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[tokio::test]
async fn with_another_server_the_texts_are_written_in_open_projects_only() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("instruction-shared").await;
    std::fs::write(&h.app.settings.location.config, "server:\n  memoryEnabled: true\n").unwrap();
    h.app.link_shared.store(true, std::sync::atomic::Ordering::Relaxed);
    let writes = || h.native.memory_writes.lock().unwrap().len();

    sync(&h, true).await.unwrap();
    assert_eq!(writes(), 1, "a folder of an open project");
    h.app.inner.lock().unwrap().workspaces.clear();
    h.app.instructions.invalidate();
    sync(&h, true).await.unwrap();
    assert_eq!(writes(), 1, "no open project");
}

#[tokio::test]
async fn a_new_memory_title_never_rewrites_an_already_written_conversation() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("instruction-freeze").await;
    std::fs::write(&h.app.settings.location.config, "server:\n  memoryEnabled: true\n").unwrap();
    sync(&h, true).await.unwrap();
    assert_eq!(h.native.memory_writes.lock().unwrap().as_slice(), [Method::PUT]);

    let save = serde_json::json!({
        "action": "save",
        "scope": "global",
        "title": "Second",
        "type": "fact",
        "text": "Saved.",
    });
    crate::memory::tool_call(&h.app, SESSION, &save, tokio_util::sync::CancellationToken::new()).await.unwrap();
    sync(&h, true).await.unwrap();
    assert_eq!(h.native.memory_writes.lock().unwrap().as_slice(), [Method::PUT]);

    sync(&h, false).await.unwrap();
    sync(&h, true).await.unwrap();
    assert_eq!(h.native.memory_writes.lock().unwrap().as_slice(), [Method::PUT, Method::DELETE, Method::PUT]);

    // An unrelated server setting change must not force another rewrite.
    crate::settings::patch_owner(
        &h.app,
        crate::settings::Kind::Config,
        "server",
        serde_json::json!({ "environmentVariables": { "X": "1" } }),
    )
    .map_err(|e| e.message())
    .unwrap();
    sync(&h, true).await.unwrap();
    assert_eq!(h.native.memory_writes.lock().unwrap().as_slice(), [Method::PUT, Method::DELETE, Method::PUT]);

    // Toggling memoryEnabled false -> true without an intermediate sync(false) still rewrites on the next turn.
    crate::settings::patch_owner(
        &h.app,
        crate::settings::Kind::Config,
        "server",
        serde_json::json!({ "memoryEnabled": false }),
    )
    .map_err(|e| e.message())
    .unwrap();
    crate::settings::patch_owner(
        &h.app,
        crate::settings::Kind::Config,
        "server",
        serde_json::json!({ "memoryEnabled": true }),
    )
    .map_err(|e| e.message())
    .unwrap();
    sync(&h, true).await.unwrap();
    assert_eq!(
        h.native.memory_writes.lock().unwrap().as_slice(),
        [Method::PUT, Method::DELETE, Method::PUT, Method::PUT]
    );
}
