use super::super::*;
use super::*;
use crate::platform::reads::Reads;
use std::sync::Arc;

#[cfg(feature = "test-support")]
#[test]
fn returning_to_sessions_keeps_the_file_draft_and_blocks_closing_its_tab() {
    use crate::workspace;
    let (mut s, http) = platform::block_on(async {
        let http = Http::new().await;
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        s.workspace = Some(workspace::Ui::new());
        workspace::connected(&mut s);
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        workspace::opened(&mut s, &project);
        let mut files = http.ui(s.documents.clone(), "tab-0");
        open(&mut files, &http, "first.txt", "YQ==", "a").await;
        edit(&mut files, "unsaved edit");
        s.files = Some(files);
        (s, http)
    });
    crate::launcher::back(&mut s);
    assert!(s.screen.is_launcher() && s.files.is_none());
    let mut rt = rune::Runtime::new(s, crate::view, (1000.0, 800.0), rune::Env::new(false, 1.0));
    rt.update(|s, tx| workspace::close(s, "tab-0", tx));
    assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-0");
    rt.update(|s, tx| workspace::new_tab(s, tx));
    rt.update(|s, tx| workspace::close(s, "tab-0", tx));
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().snapshot().tabs.len(),
        2
    );
    platform::block_on(async {
        let mut files = http.ui(rt.state.documents.clone(), "tab-0");
        open(&mut files, &http, "first.txt", "YQ==", "unsaved edit").await;
        edit(&mut files, "a");
    });
    rt.update(|s, tx| workspace::close(s, "tab-0", tx));
    assert_eq!(
        rt.state.workspace.as_ref().unwrap().snapshot().tabs.len(),
        1
    );
}

#[test]
fn reopening_during_write_waits_for_ack_before_admitting_a_fresh_read() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut ui = http.ui(Store::default(), "tab-a");
        open(&mut ui, &http, "first.txt", "YQ==", "a").await;
        edit(&mut ui, "b");
        save(&mut ui);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "YQ==", Some("v1"))
            .await;
        let put = request(&mut ui, &http, "PUT", "first.txt").await;
        ui.close_reader();
        ui.open("first.txt".into());
        ui.poll(20.0);
        http.quiet().await;
        assert!(ui.document.pending());
        assert_eq!(ui.document.edit().text, "b");
        put.reply(204, serde_json::Value::Null).await;
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "Yg==", Some("v2"))
            .await;
        poll(&mut ui, |ui| !ui.reader.busy() && !ui.document.pending()).await;
        assert_eq!(ui.document.edit().text, "b");
        assert!(!ui.document.dirty());
    });
}

#[test]
fn save_requires_a_post_gesture_read_and_retains_edits_after_departure() {
    platform::block_on(async {
        let http = Http::new().await;
        let store = Store::default();
        let mut ui = http.ui(store.clone(), "tab-a");
        open(&mut ui, &http, "first.txt", "YQ==", "a").await;
        edit(&mut ui, "b");
        ui.reader.refresh();
        let old = request(&mut ui, &http, "GET", "first.txt").await;
        save(&mut ui);
        let fresh = request(&mut ui, &http, "GET", "first.txt").await;
        http.quiet().await;
        drop(old);
        fresh
            .preview("first.txt", "YQ==", Some("after-gesture"))
            .await;
        let put = request(&mut ui, &http, "PUT", "first.txt").await;
        assert_eq!(
            put.body,
            serde_json::json!({"contents":"b", "expectedVersion":"after-gesture"})
        );
        edit(&mut ui, "c");
        let first = ui.document.key().unwrap().clone();
        ui.close_reader();
        open(&mut ui, &http, "other.txt", "eA==", "x").await;
        put.reply(204, serde_json::Value::Null).await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while lock(&store.open(&first)).pending.is_some() {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        assert!(store.has_tab_edits("tab-a"));
        assert_eq!(ui.document.edit().text, "x");
        ui.close_reader();
        let mut another_session = http.backend.clone();
        another_session.session = "other-session".into();
        let mut resumed = Ui::new(
            another_session,
            "/private".into(),
            Reads::default(),
            Arc::new(|| {}),
        )
        .with_documents(store.clone(), "tab-a".into());
        resumed.online(true);
        resumed.open("first.txt".into());
        assert_eq!(resumed.document.edit().text, "c");
        assert_eq!(
            lock(resumed.document.draft.as_ref().unwrap())
                .original
                .as_ref()
                .map(|original| original.text.as_str()),
            Some("b")
        );
        request(&mut resumed, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "Yg==", Some("v3"))
            .await;
        poll(&mut resumed, |ui| !ui.reader.busy()).await;
        assert_eq!(resumed.document.edit().text, "c");
        save(&mut resumed);
        request(&mut resumed, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "Yg==", Some("v4"))
            .await;
        let put = request(&mut resumed, &http, "PUT", "first.txt").await;
        assert_eq!(put.body["contents"], "c");
        put.reply(204, serde_json::Value::Null).await;
        poll(&mut resumed, |ui| !ui.document.pending()).await;
        assert!(!resumed.document.dirty());
        // Closing the reader synchronizes the latest clean baseline in the registry.
        resumed.close_reader();
        assert!(!store.has_tab_edits("tab-a"));
        http.quiet().await;
    });
}

#[test]
fn closing_and_suspending_fence_checks_edits_and_old_decisions() {
    platform::block_on(async {
        let http = Http::new().await;
        let store = Store::default();
        let mut ui = http.ui(store.clone(), "tab-a");
        open(&mut ui, &http, "first.txt", "YQ==", "a").await;
        edit(&mut ui, "b");
        let departed = ui.document.scope();
        save(&mut ui);
        let held = request(&mut ui, &http, "GET", "first.txt").await;
        ui.activate(false);
        assert!(!ui.document.pending());
        drop(held);
        http.quiet().await;
        ui.activate(true);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "YQ==", Some("v2"))
            .await;
        poll(&mut ui, |ui| !ui.reader.busy()).await;
        assert_eq!(ui.document.edit().text, "b");
        open(&mut ui, &http, "other.txt", "eA==", "x").await;
        ui.document.input(departed).replace_text("stale");
        ui.document.changed(departed);
        edit(&mut ui, "y");
        ui.save_document(departed);
        assert_eq!(ui.document.edit().text, "y");
        assert!(!ui.document.pending());
        http.quiet().await;
        let mut different_instance = http.ui(store, "tab-b");
        open(&mut different_instance, &http, "first.txt", "YQ==", "a").await;
        assert!(!different_instance.document.dirty());
    });
}

#[test]
fn trailing_read_is_fenced_at_write_admission_before_the_next_frame() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut ui = http.ui(Store::default(), "tab-a");
        open(&mut ui, &http, "first.txt", "YQ==", "a").await;
        edit(&mut ui, "b");
        save(&mut ui);
        let preflight = request(&mut ui, &http, "GET", "first.txt").await;
        ui.reader.refresh();
        preflight
            .preview("first.txt", "YQ==", Some("before-write"))
            .await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while ui.reader.receipt().0 < 2 {
            assert!(Instant::now() < deadline);
            ui.reader.poll(20.0);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        let stale = http.request("GET", "first.txt").await;
        ui.document.poll(&mut ui.reader);
        let put = http.request("PUT", "first.txt").await;
        assert_eq!(put.body["contents"], "b");
        let old = stale
            .try_reply(
                200,
                serde_json::json!({
                    "workspaceId":"owned", "relativePath":"first.txt", "encoding":"base64",
                    "contents":"YQ==", "version":"before-write"
                }),
            )
            .await;
        if let Err(error) = old {
            assert!(matches!(
                error.kind(),
                std::io::ErrorKind::BrokenPipe
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::ConnectionAborted
                    | std::io::ErrorKind::NotConnected
            ));
        }
        put.reply(204, serde_json::Value::Null).await;
        let deadline = Instant::now() + Duration::from_secs(3);
        while ui.document.writing() {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        ui.poll(20.0);
        assert_eq!(
            ui.document.edit().text,
            "b",
            "the old GET loses authority before PUT dispatch"
        );
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "Yg==", Some("after-write"))
            .await;
        poll(&mut ui, |ui| !ui.reader.busy()).await;
        assert_eq!(ui.document.edit().text, "b");
        assert!(!ui.document.dirty());
        http.quiet().await;
    });
}

#[test]
fn editing_a_large_file_does_not_reduce_its_memory_charge() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    platform::block_on(async {
        let http = Http::new().await;
        let store = Store::default();
        let mut ui = http.ui(store.clone(), "memory");
        let text = "a".repeat(300_000);
        open(&mut ui, &http, "first.txt", &STANDARD.encode(&text), &text).await;
        let bytes = |ui: &Ui| ui.retained_bytes(&mut Default::default()) + store.retained_bytes();
        let clean = bytes(&ui);
        edit(&mut ui, &(text + "b"));
        assert!(bytes(&ui) >= clean, "dirty buffers still occupy memory");
    });
}
