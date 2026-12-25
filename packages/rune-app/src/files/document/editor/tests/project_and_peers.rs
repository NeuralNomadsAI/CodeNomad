use super::super::*;
use super::*;
use crate::platform::reads::Reads;
use std::sync::Arc;

#[test]
fn reopening_requires_a_fresh_native_project_identity_after_git_init() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut ui = http.ui(Store::default(), "first");
        ui.document.set_project(Project {
            id: "owned".into(),
            path: "/private".into(),
            temporary: false,
        });
        for (project, expected) in [("global", None), ("initialized", Some("initialized"))] {
            ui.open("first.txt".into());
            assert!(!ui.document.editable());
            for _ in 0..2 {
                let request = http.accept().await;
                if request.header.contains("/instance/api/location") {
                    request.reply(200, serde_json::json!({"data": {"directory": "/private", "project": {"id": project}}})).await;
                } else {
                    assert!(request.header.contains("/files/preview"));
                    request.preview("first.txt", "YQ==", Some("v1")).await;
                }
                ui.poll(20.0);
            }
            poll(&mut ui, |ui| ui.document.editable()).await;
            assert_eq!(
                ui.document.key().unwrap().native_project.as_deref(),
                expected
            );
            ui.close_reader();
        }
    });
}

#[test]
fn line_target_survives_when_preview_resolves_before_project_read() {
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use rune_theme_codenomad::markdown::bare_paths::FileLineTarget;

    platform::block_on(async {
        let http = Http::new().await;
        let mut ui = http
            .ui(Store::default(), "tab-line-race")
            .with_draft_project(Project {
                id: "owned".into(),
                path: "/private".into(),
                temporary: false,
            });
        let file_text = "line1\nline2\nabcdefgh\nline4\nline5\n";
        let target = FileLineTarget {
            start_line: 2,
            start_col: None,
            end_line: Some(4),
        };
        assert!(ui.open_session_path_at("/private".into(), "src/app.ts".into(), Some(target)));
        assert!(!ui.document.editable());
        ui.poll(20.0);

        let mut preview_req = None;
        let mut location_req = None;
        for _ in 0..2 {
            let req = http.accept().await;
            if req.header.contains("/instance/api/location") {
                location_req = Some(req);
            } else {
                assert!(req.header.contains("/files/preview"), "{}", req.header);
                preview_req = Some(req);
            }
        }
        let preview_req = preview_req.expect("preview request");
        let location_req = location_req.expect("location request");

        // Resolve `/files/preview` BEFORE `project_read` settles on the placeholder draft.
        preview_req
            .preview("src/app.ts", &STANDARD.encode(file_text), Some("v1"))
            .await;
        poll(&mut ui, |ui| {
            !ui.reader.busy() && ui.document.edit().text == file_text
        })
        .await;
        assert!(!ui.document.editable());
        assert_eq!(ui.document.pending_target, Some(target));

        // Now resolve `project_read`; the real attached draft must still jump to lines 2..=4.
        location_req
            .reply(
                200,
                serde_json::json!({
                    "data": {
                        "directory": "/private",
                        "project": {"id": "initialized"}
                    }
                }),
            )
            .await;
        poll(&mut ui, |ui| {
            ui.document.editable() && ui.document.edit().text == file_text
        })
        .await;
        assert_eq!(
            ui.document.key().unwrap().native_project.as_deref(),
            Some("initialized")
        );
        assert_eq!(ui.document.edit().anchor, "line1\n".len());
        assert_eq!(
            ui.document.edit().focus,
            "line1\nline2\nabcdefgh\nline4".len()
        );
        assert_eq!(ui.document.pending_target, None);
        http.quiet().await;
    });
}

fn project_ui(http: &Http, store: Store, instance: &str) -> Ui {
    http.ui(store, instance).with_draft_project(Project {
        id: http.backend.workspace.clone(),
        path: "/private".into(),
        temporary: false,
    })
}

#[test]
fn late_project_failure_invalidates_the_read_only_preview() {
    platform::block_on(async {
        let http = Http::new().await;
        let mut ui = project_ui(&http, Store::default(), "tab-a");
        ui.open("first.txt".into());
        let location = http.accept().await;
        assert!(location.header.contains("/instance/api/location"));
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "YQ==", Some("v1"))
            .await;
        poll(&mut ui, |ui| !ui.reader.busy()).await;
        assert!(!ui.poll(20.0));
        location.reply(500, serde_json::json!({})).await;
        http::wait(async {
            loop {
                let changed = ui.poll(20.0);
                if ui.document.project_error() {
                    assert!(changed, "the reader must render the error and retry action");
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
    });
}

#[test]
fn reopening_during_put_rejects_preview_from_before_project_resolution() {
    platform::block_on(async {
        let http = Http::new().await;
        let store = Store::default();
        let mut ui = project_ui(&http, store.clone(), "tab-a");
        let location = serde_json::json!({"data": {
            "directory": "/private", "project": {"id": "global"}
        }});
        ui.open("first.txt".into());
        http.accept().await.reply(200, location.clone()).await;
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "YQ==", Some("v1"))
            .await;
        poll(&mut ui, |ui| ui.document.editable()).await;
        edit(&mut ui, "b");
        save(&mut ui);
        request(&mut ui, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "YQ==", Some("v1"))
            .await;
        let put = request(&mut ui, &http, "PUT", "first.txt").await;
        ui.close_reader();
        ui.open("first.txt".into());
        let identity = http.accept().await;
        assert!(identity.header.contains("/instance/api/location"));
        ui.poll(20.0);
        if ui.reader.busy() {
            http.request("GET", "first.txt")
                .await
                .preview("first.txt", "YQ==", Some("v1"))
                .await;
            poll(&mut ui, |ui| !ui.reader.busy()).await;
        }
        put.reply(204, serde_json::Value::Null).await;
        poll(&mut ui, |_| !store.has_tab_edits("tab-a")).await;
        identity.reply(200, location).await;
        poll(&mut ui, |ui| ui.document.editable() || ui.reader.busy()).await;
        if ui.reader.busy() {
            http.request("GET", "first.txt")
                .await
                .preview("first.txt", "Yg==", Some("v2"))
                .await;
            poll(&mut ui, |ui| !ui.reader.busy()).await;
        }
        assert_eq!(ui.document.edit().text, "b");
    });
}

async fn attested_writer() -> (Http, Store, Ui, serde_json::Value) {
    use serde_json::json;

    let http = Http::new().await;
    let backend = http.backend.clone();
    let attest = tokio::spawn(async move { backend.attest_server().await });
    let meta = http.accept().await;
    assert!(meta.header.starts_with("GET /api/meta "));
    meta.reply(200, json!({"apiContract":1,"serverId":"installation"}))
        .await;
    assert_eq!(http::wait(attest).await.unwrap().unwrap(), "installation");
    assert_eq!(http.backend.client.server_identity(), Some("installation"));

    let store = Store::default();
    let mut writer = project_ui(&http, store.clone(), "tab-a");
    let location = json!({"data":{"directory":"/private","project":{"id":"native"}}});
    writer.open("first.txt".into());
    http.accept().await.reply(200, location.clone()).await;
    request(&mut writer, &http, "GET", "first.txt")
        .await
        .preview("first.txt", "YQ==", Some("v1"))
        .await;
    poll(&mut writer, |ui| ui.document.editable()).await;
    (http, store, writer, location)
}

async fn begin_put(http: &Http, store: &Store, writer: &mut Ui) -> Request {
    edit(writer, "b");
    assert!(store.has_saved_file_drafts());
    save(writer);
    request(writer, http, "GET", "first.txt")
        .await
        .preview("first.txt", "YQ==", Some("v1"))
        .await;
    let put = request(writer, http, "PUT", "first.txt").await;
    assert_eq!(put.body["contents"], "b");
    writer.activate(false);
    put
}

async fn open_peer(http: &mut Http, store: Store) -> (Ui, Request) {
    http.backend.workspace = "peer".into();
    http.backend.session = "other-session".into();
    let mut peer = project_ui(http, store, "tab-b");
    peer.open("first.txt".into());
    let identity = http.accept().await;
    assert!(
        identity
            .header
            .contains("/workspaces/peer/instance/api/location")
    );
    peer.poll(20.0);
    (peer, identity)
}

async fn peer_preview(http: &Http, contents: &str, version: &str) {
    use serde_json::json;

    let get = http.accept().await;
    assert!(
        get.header
            .starts_with("GET /api/workspaces/peer/files/preview?")
    );
    get.reply(
        200,
        json!({"workspaceId":"peer", "relativePath":"first.txt", "encoding":"base64",
            "contents":contents, "version":version}),
    )
    .await;
}

#[test]
fn app_delta_reconciled_save_retires_peer_preview_before_reactivation() {
    platform::block_on(async {
        let (mut http, store, mut writer, location) = attested_writer().await;
        writer.activate(false);
        let (mut peer, identity) = open_peer(&mut http, store.clone()).await;
        peer_preview(&http, "YQ==", "v1").await;
        poll(&mut peer, |ui| !ui.reader.busy()).await;
        assert_eq!(peer.document.edit().text, "a");
        assert!(!peer.document.editable());
        peer.activate(false);

        writer.activate(true);
        edit(&mut writer, "b");
        save(&mut writer);
        request(&mut writer, &http, "GET", "first.txt")
            .await
            .preview("first.txt", "Yg==", Some("v2"))
            .await;
        poll(&mut writer, |ui| !ui.document.pending()).await;
        assert!(!writer.document.dirty() && !store.has_saved_file_drafts());
        writer.activate(false);

        identity.reply(200, location).await;
        poll(&mut peer, |ui| ui.document.edit().text == "b").await;
        peer.activate(true);
        poll(&mut peer, |ui| ui.reader.busy()).await;
        // The fresh GET is still outstanding. The old receipt must not undo the save.
        assert_eq!(peer.document.edit().text, "b");
        peer_preview(&http, "Yg==", "v2").await;
        poll(&mut peer, |ui| !ui.reader.busy()).await;
        writer.activate(true);
        assert_eq!(writer.document.edit().text, "b");
    });
}

#[test]
fn app_review_peer_opened_during_put_cannot_roll_back_the_saved_document() {
    platform::block_on(async {
        let (mut http, store, mut writer, location) = attested_writer().await;
        let put = begin_put(&http, &store, &mut writer).await;
        let (mut peer, identity) = open_peer(&mut http, store.clone()).await;
        if peer.reader.busy() {
            peer_preview(&http, "YQ==", "v1").await;
            poll(&mut peer, |ui| !ui.reader.busy()).await;
            assert!(!peer.document.editable());
        }

        put.reply(204, serde_json::Value::Null).await;
        poll(&mut writer, |ui| {
            !ui.document.pending() && !store.has_saved_file_drafts()
        })
        .await;
        identity.reply(200, location).await;
        poll(&mut peer, |ui| ui.document.editable() || ui.reader.busy()).await;
        if peer.reader.busy() {
            peer_preview(&http, "Yg==", "v2").await;
        }
        poll(&mut peer, |ui| ui.document.editable() && !ui.reader.busy()).await;
        writer.activate(true);
        assert_eq!(
            (
                writer.document.edit().text.as_str(),
                peer.document.edit().text.as_str()
            ),
            ("b", "b")
        );
        assert!(!peer.document.dirty() && !writer.document.dirty());
    });
}

#[test]
fn app_review_put_fences_an_earlier_peer_read_only_in_the_same_checkout() {
    platform::block_on(async {
        let (http, store, mut writer, location) = attested_writer().await;
        let mut peer = project_ui(&http, store.clone(), "tab-b");
        peer.open("first.txt".into());
        http.accept().await.reply(200, location.clone()).await;
        let stale = request(&mut peer, &http, "GET", "first.txt").await;
        poll(&mut peer, |ui| ui.document.editable()).await;
        let put = begin_put(&http, &store, &mut writer).await;

        let mut other = project_ui(&http, store.clone(), "tab-c");
        other.browse("/other".into());
        other.open("first.txt".into());
        http.accept().await.reply(200, location).await;
        other.poll(20.0);
        assert!(other.reader.busy(), "an independent checkout can read now");
        let get = http.accept().await;
        assert!(get.header.contains("directory=%2Fother"));
        get.preview("first.txt", "eA==", Some("v1")).await;
        poll(&mut other, |ui| ui.document.editable()).await;
        assert_eq!(other.document.edit().text, "x");

        // The entire write settles between two polls of the peer.
        put.reply(204, serde_json::Value::Null).await;
        poll(&mut writer, |ui| !ui.document.pending()).await;
        stale.preview("first.txt", "YQ==", Some("v1")).await;
        let fresh = request(&mut peer, &http, "GET", "first.txt").await;
        assert_eq!(peer.document.edit().text, "b");
        fresh.preview("first.txt", "Yg==", Some("v2")).await;
        poll(&mut peer, |ui| !ui.reader.busy()).await;
        assert_eq!(peer.document.edit().text, "b");
        assert!(!other.poll(20.0));
    });
}

#[test]
fn poll_clears_project_read_and_sets_error_when_channel_closes() {
    let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let wake: Wake = Arc::new(|| {});
    let mut reader = Reader::new(backend.clone(), Reads::default(), wake.clone());
    let mut editor = Editor::new(backend, Store::default(), "test".into(), wake);
    let (out, rx) = bounded(1);
    editor.project_read = Some(rx);

    assert!(!editor.poll(&mut reader));
    assert!(editor.project_read.is_some());
    assert!(!editor.project_error());

    drop(out);
    assert!(editor.poll(&mut reader));
    assert!(editor.project_read.is_none());
    assert!(editor.project_error());
}

async fn reopened_preview(request: Request, path: &str, contents: &str, version: &str) {
    let data = serde_json::json!({"workspaceId": "reopened", "relativePath": path,
        "encoding": "base64", "contents": contents, "version": version});
    request.reply(200, data).await;
}

/// Answers the project and file reads of `path`, which holds "a", under the new folder ID.
async fn open_reopened(ui: &mut Ui, http: &Http, path: &str) {
    for _ in 0..2 {
        let request = driven(ui, http.accept()).await;
        assert!(
            request.header.starts_with("GET /api/workspaces/reopened/")
                || request.header.starts_with("GET /workspaces/reopened/"),
            "{}",
            request.header
        );
        if request.header.contains("/instance/api/location") {
            let location =
                serde_json::json!({"directory": "/private", "project": {"id": "global"}});
            request.reply(200, location).await;
        } else {
            reopened_preview(request, path, "YQ==", "v1").await;
        }
    }
    poll(ui, |ui| {
        ui.document.editable() && ui.document.edit().text == "a"
    })
    .await;
}

/// A replaced server gives the folder a new ID and listens elsewhere.
#[test]
fn files_after_a_replaced_server_are_read_and_saved_under_the_new_folder_id() {
    let former = Http::attested("installation", &[]);
    let next = Http::attested("installation", &[]);
    platform::block_on(async {
        let mut ui = project_ui(&former, Store::default(), "tab-a");
        ui.open("first.txt".into());
        ui.poll(20.0);
        // The server dies before it answers the project and the file.
        let _unanswered = [former.accept().await, former.accept().await];
        let mut backend = next.backend.clone();
        backend.workspace = "reopened".into();
        ui.reattach(&backend);
        ui.online(true);
        open_reopened(&mut ui, &next, "first.txt").await;

        ui.open("second.txt".into());
        open_reopened(&mut ui, &next, "second.txt").await;
        edit(&mut ui, "b");
        save(&mut ui);
        // Changed on disk meanwhile: the usual conflict.
        let check = driven(&mut ui, next.accept()).await;
        reopened_preview(check, "second.txt", "Yw==", "v2").await;
        poll(&mut ui, |ui| ui.document.confirmation().is_some()).await;
        let id = ui.document.confirmation().unwrap().id;
        ui.confirm_document(id, true);
        let put = driven(&mut ui, next.accept()).await;
        assert!(
            put.header.starts_with("PUT /api/workspaces/reopened/files"),
            "{}",
            put.header
        );
        assert_eq!(put.body["contents"], "b");
        put.reply(204, serde_json::Value::Null).await;
        poll(&mut ui, |ui| !ui.document.dirty()).await;
    });
}
