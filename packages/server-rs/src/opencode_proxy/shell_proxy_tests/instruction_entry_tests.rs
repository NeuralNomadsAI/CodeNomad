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
