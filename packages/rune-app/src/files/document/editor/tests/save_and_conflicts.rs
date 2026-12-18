use super::super::*;
use super::*;

#[test]
fn closing_a_peer_reader_keeps_the_save_check_owned_by_the_requesting_reader() {
    platform::block_on(async {
        let http = Http::new().await;
        let store = Store::default();
        let mut first = http.ui(store.clone(), "first");
        let mut peer = http.ui(store, "peer");
        open(&mut first, &http, "first.txt", "YQ==", "a").await;
        peer.document.draft = first.document.draft.clone();
        edit(&mut first, "edited");
        save(&mut first);
        let check = request(&mut first, &http, "GET", "first.txt").await;
        peer.close_reader();
        assert!(first.document.pending());
        check.preview("first.txt", "YQ==", Some("v1")).await;
        let put = request(&mut first, &http, "PUT", "first.txt").await;
        assert_eq!(put.body["contents"], "edited");
        put.reply(204, serde_json::Value::Null).await;
        poll(&mut first, |ui| {
            !ui.document.pending() && !ui.document.dirty()
        })
        .await;
    });
}

#[test]
fn a_detached_save_updates_the_fingerprint_of_edits_made_during_the_put() {
    platform::block_on(async {
        let http = Http::new().await;
        let store = Store::default();
        let mut ui = http.ui(store.clone(), "first");
        open(&mut ui, &http, "first.txt", "YQ==", "a").await;
        let key = ui.document.key.clone().unwrap();
        let durable = SavedKey {
            server: "installation".into(),
            project: "/private".into(),
            native_project: None,
            directory: key.directory.clone(),
            path: key.path.clone(),
        };
        ui.document.saved_key = Some(durable.clone());
        edit(&mut ui, "b");
        save(&mut ui);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "YQ==", Some("v1"))
            .await;
        let put = request(&mut ui, &http, "PUT", "first.txt").await;
        edit(&mut ui, "c");
        let shared = ui.document.draft.clone().unwrap();
        ui.close_reader();
        let fingerprint = format!("\"{}\"", "b".repeat(64));
        put.send(
            &format!("HTTP/1.1 204 No Content\r\nETag: {fingerprint}\r\nConnection: close\r\n\r\n"),
            b"",
        )
        .await;
        poll(&mut ui, |_| lock(&shared).pending.is_none()).await;
        let (_, bytes) = store.file_draft_snapshot(0).unwrap();
        let reopened = Store::default();
        assert!(reopened.hydrate_file_drafts(&bytes));
        let draft = reopened.open_saved(&key, Some(&durable));
        assert_eq!(lock(&draft).version.as_deref(), Some(fingerprint.as_str()));
        assert_eq!(lock(&draft).text, "c");
        for (etag, contents, conflict) in
            [(fingerprint.as_str(), "Yg==", false), ("v1", "YQ==", true)]
        {
            let fresh = Store::default();
            assert!(fresh.hydrate_file_drafts(&bytes));
            let mut editor = http.ui(fresh.clone(), "reopened");
            editor.open("first.txt".into());
            editor.document.draft = Some(fresh.open_saved(&key, Some(&durable)));
            request(&mut editor, &http, "GET", "first.txt")
                .await
                .preview("first.txt", contents, Some(etag))
                .await;
            poll(&mut editor, |ui| ui.reader.receipt().1 && !ui.reader.busy()).await;
            assert_eq!(
                editor.document.error()
                    == Some(Error::Conflict(
                        codenomad_client::files::WriteConflict::ChangedOnDisk
                    )),
                conflict
            );
            assert!(editor.document.dirty());
        }
    });
}

fn cached_listing(ui: &mut Ui) {
    use codenomad_client::files::{Entry, EntryKind};
    ui.tree.activate(true);
    let listing = ui.tree.load(".", false).unwrap();
    assert!(ui.tree.complete(
        listing,
        Ok(vec![Entry {
            name: "first.txt".into(),
            path: "first.txt".into(),
            kind: EntryKind::File,
            absolute_path: None,
            directory_identity: None,
            size: Some(1),
            modified_at: None,
        }]),
        Ok
    ));
    assert!(ui.tree.take_refresh().is_empty());
    ui.tree.activate(false);
}

#[test]
fn saved_document_invalidates_its_listing_without_a_watch_event() {
    platform::block_on(async {
        let http = Http::new().await;
        let store = Store::default();
        let mut ui = http.ui(store.clone(), "tab-a");
        let mut other = http.ui(store, "tab-b");
        open(&mut ui, &http, "first.txt", "YQ==", "a").await;
        for files in [&mut ui, &mut other] {
            cached_listing(files);
        }
        edit(&mut ui, "bbbb");
        save(&mut ui);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "YQ==", Some("v1"))
            .await;
        let put = request(&mut ui, &http, "PUT", "first.txt").await;
        assert_eq!(put.body["contents"], "bbbb");
        put.reply(204, serde_json::Value::Null).await;
        poll(&mut ui, |ui| !ui.document.pending()).await;
        ui.poll(20.0);
        other.poll(20.0);
        ui.tree.activate(true);
        other.tree.activate(true);
        assert!(!ui.tree.take_refresh().is_empty());
        assert!(other.tree.take_refresh().is_empty());
    });
}

#[test]
fn reconciled_content_invalidates_listing_without_replaying_a_write() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut ui = http.ui(Store::default(), "tab-a");
        open(&mut ui, &http, "first.txt", "YQ==", "a").await;
        cached_listing(&mut ui);
        edit(&mut ui, "bbbb");
        save(&mut ui);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "YmJiYg==", Some("already-written"))
            .await;
        poll(&mut ui, |ui| !ui.document.pending()).await;
        ui.poll(20.0);
        assert!(!ui.document.dirty());
        ui.tree.activate(true);
        assert!(!ui.tree.take_refresh().is_empty());
        http.quiet().await;
    });
}

#[test]
fn overwrite_and_discard_decisions_are_scoped_and_writes_require_versions() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut ui = http.ui(Store::default(), "tab-a");
        open(&mut ui, &http, "first.txt", "YQ==", "a").await;
        edit(&mut ui, "b");
        save(&mut ui);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "YQ==", None)
            .await;
        poll(&mut ui, |ui| !ui.document.pending()).await;
        assert_eq!(ui.document.error(), Some(Error::MissingVersion));
        http.quiet().await;
        save(&mut ui);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "eA==", Some("v2"))
            .await;
        poll(&mut ui, |ui| ui.document.confirmation().is_some()).await;
        let old = ui.document.confirmation().unwrap();
        assert_eq!(old.decision, Decision::Overwrite);
        ui.confirm_document(old.id, false);
        assert!(ui.document.dirty());
        http.quiet().await;
        save(&mut ui);
        let checking = request(&mut ui, &http, "GET", "first.txt").await;
        edit(&mut ui, "c");
        checking.preview("first.txt", "eA==", Some("v3")).await;
        poll(&mut ui, |ui| ui.document.confirmation().is_some()).await;
        let current = ui.document.confirmation().unwrap();
        assert_ne!(old.id, current.id);
        ui.confirm_document(old.id, true);
        assert_eq!(ui.document.confirmation(), Some(current));
        ui.confirm_document(current.id, true);
        let put = request(&mut ui, &http, "PUT", "first.txt").await;
        assert_eq!(put.body["expectedVersion"], "v3");
        assert_eq!(put.body["contents"], "b");
        put.reply(204, serde_json::Value::Null).await;
        poll(&mut ui, |ui| !ui.document.pending()).await;
        assert_eq!(ui.document.edit().text, "c");
        assert!(ui.document.dirty());
        save(&mut ui);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "Yg==", Some("v4"))
            .await;
        let put = request(&mut ui, &http, "PUT", "first.txt").await;
        assert_eq!(put.body["contents"], "c");
        put.reply(409, serde_json::json!({})).await;
        poll(&mut ui, |ui| !ui.document.pending()).await;
        assert_eq!(
            ui.document.error(),
            Some(Error::Conflict(
                codenomad_client::files::WriteConflict::Other
            ))
        );
        http.quiet().await;
        ui.refresh_document(ui.document.scope());
        let discard = ui.document.confirmation().unwrap();
        assert_eq!(discard.decision, Decision::Discard);
        ui.confirm_document(discard.id, false);
        assert_eq!(ui.document.edit().text, "c");
        ui.refresh_document(ui.document.scope());
        let discard = ui.document.confirmation().unwrap();
        ui.confirm_document(discard.id, true);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "eA==", Some("v4"))
            .await;
        poll(&mut ui, |ui| ui.document.edit().text == "x").await;
        assert!(!ui.document.dirty());
    });
}

#[test]
fn lost_write_acknowledgement_reconciles_before_an_explicit_new_save() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut ui = http.ui(Store::default(), "tab-a");
        open(&mut ui, &http, "first.txt", "YQ==", "a").await;
        edit(&mut ui, "b");
        save(&mut ui);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "YQ==", Some("v2"))
            .await;
        let put = request(&mut ui, &http, "PUT", "first.txt").await;
        assert_eq!(put.body["contents"], "b");
        drop(put);
        poll(&mut ui, |ui| !ui.document.pending()).await;
        assert_eq!(ui.document.error(), Some(Error::Uncertain));
        http.quiet().await;
        edit(&mut ui, "c");
        save(&mut ui);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "Yg==", Some("v3"))
            .await;
        let put = request(&mut ui, &http, "PUT", "first.txt").await;
        assert_eq!(
            put.body,
            serde_json::json!({"contents":"c", "expectedVersion":"v3"})
        );
        put.reply(204, serde_json::Value::Null).await;
        poll(&mut ui, |ui| !ui.document.pending()).await;
        assert!(!ui.document.dirty());
        http.quiet().await;
    });
}

#[test]
fn typed_put_refusals_preserve_their_specific_save_error_variants() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut ui = http.ui(Store::default(), "tab-typed-put");
        open(&mut ui, &http, "first.txt", "YQ==", "a").await;
        edit(&mut ui, "b");
        for (status, body, expected) in [
            (
                413,
                serde_json::json!({"error": "Too large"}),
                Error::TooLarge,
            ),
            (
                403,
                serde_json::json!({"error": "Forbidden"}),
                Error::AccessDenied,
            ),
            (
                401,
                serde_json::json!({"error": "Unauthorized"}),
                Error::Unauthorized,
            ),
            (
                404,
                serde_json::json!({"error": "Workspace not found"}),
                Error::WorkspaceUnavailable,
            ),
            (
                404,
                serde_json::json!({"error": "Missing"}),
                Error::NotFound,
            ),
        ] {
            save(&mut ui);
            request(&mut ui, &http, "GET", "first.txt")
                .await
                .preview("first.txt", "YQ==", Some("v2"))
                .await;
            let put = request(&mut ui, &http, "PUT", "first.txt").await;
            put.reply(status, body).await;
            poll(&mut ui, |ui| !ui.document.pending()).await;
            assert_eq!(ui.document.error(), Some(expected));
        }
        http.quiet().await;
    });
}

#[test]
fn clean_undo_after_a_lost_acknowledgement_can_refresh_without_replaying() {
    platform::block_on(async {
        let http = Http::new().await;
        let store = Store::default();
        let mut ui = http.ui(store.clone(), "tab-a");
        open(&mut ui, &http, "first.txt", "YQ==", "a").await;
        ui.document.fixture_saved_key("installation", "/private");
        edit(&mut ui, "b");
        save(&mut ui);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "YQ==", Some("v2"))
            .await;
        let put = request(&mut ui, &http, "PUT", "first.txt").await;
        assert_eq!(put.body["contents"], "b");
        edit(&mut ui, "a");
        drop(put);
        http::wait(async {
            while ui.document.writing() {
                tokio::task::yield_now().await;
            }
        })
        .await;
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "Yg==", Some("v3"))
            .await;
        poll(&mut ui, |ui| !ui.reader.busy()).await;
        assert_eq!(ui.reader.preview().unwrap().bytes.as_slice(), b"b");
        assert_eq!(ui.document.edit().text, "a");
        assert!(!ui.document.dirty());
        assert_eq!(ui.document.error(), Some(Error::Uncertain));
        http.quiet().await;
        ui.refresh_document(ui.document.scope());
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "Yg==", Some("v4"))
            .await;
        poll(&mut ui, |ui| !ui.reader.busy()).await;
        assert_eq!(ui.document.edit().text, "b");
        assert!(!ui.document.dirty());
        assert_eq!(ui.document.error(), None);
        assert!(
            !store.has_saved_file_drafts(),
            "closing the window now would restore the discarded 'a' over 'b'"
        );
        http.quiet().await;
    });
}
