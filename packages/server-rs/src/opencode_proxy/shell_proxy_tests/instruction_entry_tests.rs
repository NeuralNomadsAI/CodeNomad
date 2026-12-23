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
        h.app.instructions.writes(SESSION, Some("other"));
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
    // Memory is switched on, a client writes its entry, then the plugin does.
    h.app.instructions.invalidate();
    drop(h.app.instructions.client_write(SESSION));
    h.app.instructions.writes(SESSION, Some("other"));
    sync(&h, true).await.unwrap();
    assert_eq!(h.native.memory_writes.lock().unwrap().len(), 2, "the memory entry is written again");
    assert_eq!(h.native.guide_puts.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[tokio::test]
async fn with_another_server_the_texts_come_from_the_one_given_the_folder_last() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("instruction-shared").await;
    std::fs::write(&h.app.settings.location.config, "server:\n  memoryEnabled: true\n").unwrap();
    let claims = h.app.settings.location.base.join("claims");
    h.app.link_claims.set(claims.clone()).unwrap();
    h.app.link_shared.store(true, std::sync::atomic::Ordering::Relaxed);
    let writes = || h.native.memory_writes.lock().unwrap().len();

    sync(&h, true).await.unwrap();
    assert_eq!(writes(), 1, "a folder of an open project");
    crate::tool_link::claim::take(&h.app, h.root.to_str().unwrap());
    let note = std::fs::read_dir(&claims).unwrap().next().unwrap().unwrap().path();
    std::fs::write(&note, if cfg!(windows) { "4" } else { "1" }).unwrap();
    // Memory off here would remove the other server's entry.
    sync(&h, false).await.unwrap();
    assert_eq!(writes(), 1, "another server was given the folder since");
    std::fs::remove_file(&note).unwrap();
    sync(&h, true).await.unwrap();
    assert_eq!(writes(), 2, "the other may have written meanwhile");

    h.app.inner.lock().unwrap().workspaces.clear();
    h.app.instructions.invalidate();
    sync(&h, true).await.unwrap();
    assert_eq!(writes(), 2, "no open project");
}
