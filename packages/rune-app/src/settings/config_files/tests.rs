use super::*;
use crate::platform;
use rune::Waker;
use rune_theme_codenomad::{layout, settings as chrome};

#[cfg(not(target_arch = "wasm32"))]
async fn loaded_editor() -> (Editor, Preferences, tokio::net::TcpListener) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut prefs = Preferences::default();
    prefs.fixture_config(
        &format!("http://{}/", listener.local_addr().unwrap()),
        serde_json::json!({}),
    );
    prefs.main_wake = Some(Arc::new(|| {}));
    let backend = prefs.backend.as_ref().unwrap();
    let stamp = Editor::current_stamp(&prefs, backend);
    let editor = Editor {
        owner: Some(ServerOwner::from_backend(backend)),
        files: Some(
            ["json", "jsonc"]
                .map(|ext| api::File {
                    id: ext.into(),
                    label: ext.into(),
                    path: format!("/opencode.{ext}"),
                    language: ext.into(),
                    exists: None,
                })
                .into(),
        ),
        active: Some(0),
        original: Some("{}\n".into()),
        draft: TextEdit::new("{}\n"),
        crlf: true,
        exists: true,
        last_stamp: Some(stamp),
        verified_stamp: Some(stamp),
        ..Editor::default()
    };
    assert!(editor.can_write(&prefs));
    (editor, prefs, listener)
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_prefs_reconnect_failure_allows_selecting_another_config() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    platform::block_on(async {
        let (mut editor, prefs, listener) = loaded_editor().await;
        let wake = prefs.main_wake.as_ref().unwrap();
        prefs.authority_handle().fetch_add(1, Ordering::SeqCst);
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            editor.poll(&prefs, wake, true);
            let (mut stream, _) = listener.accept().await.unwrap();
            let first = BufReader::new(&mut stream)
                .lines()
                .next_line()
                .await
                .unwrap()
                .unwrap();
            assert!(
                first.starts_with("GET /api/config-files/json/content "),
                "{first}"
            );
            stream
                .write_all(
                    b"HTTP/1.1 503 Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await
                .unwrap();
            while editor.read.is_some() {
                editor.poll(&prefs, wake, true);
                platform::sleep(std::time::Duration::from_millis(5)).await;
            }
            assert!(editor.notice.is_some());
            editor.choose(1);
            editor.poll(&prefs, wake, true);
            let (stream, _) = listener.accept().await.unwrap();
            let line = BufReader::new(stream)
                .lines()
                .next_line()
                .await
                .unwrap()
                .unwrap();
            assert!(
                line.starts_with("GET /api/config-files/jsonc/content "),
                "{line}"
            );
        })
        .await
        .unwrap();
    });
}

#[cfg(all(not(mobile), not(target_arch = "wasm32")))]
#[test]
fn audit_prefs_crlf_size_refusal_never_marks_a_write_uncertain() {
    platform::block_on(async {
        let (mut editor, prefs, listener) = loaded_editor().await;
        editor.draft = TextEdit::new(&format!("{{}}{}\n", " ".repeat(api::MAX_CONTENT - 3)));
        assert_eq!(editor.draft.text.len(), api::MAX_CONTENT);
        editor.save(&prefs);
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while editor.busy() {
                let _ =
                    tokio::time::timeout(std::time::Duration::from_millis(5), listener.accept())
                        .await;
                editor.poll(&prefs, prefs.main_wake.as_ref().unwrap(), true);
            }
        })
        .await
        .unwrap();
        assert!(editor.dirty());
        assert!(
            !editor.has_unconfirmed_write(),
            "the oversized CRLF payload never left the client"
        );
    });
}

#[test]
fn multiline_json_renders_as_full_multiline_code_editor_not_single_line() {
    use std::{cell::RefCell, rc::Rc};

    let sample_json = "{\n  \"theme\": \"dark\",\n  \"model\": \"claude-opus\",\n  \"mcp\": {\n    \"enabled\": true\n  }\n}";
    let mut editor = Editor {
        files: Some(vec![api::File {
            id: "codenomad".into(),
            label: "CodeNomad".into(),
            path: "/home/user/.config/codenomad/config.json".into(),
            language: "json".into(),
            exists: None,
        }]),
        active: Some(0),
        exists: true,
        original: Some(sample_json.into()),
        draft: TextEdit::new(sample_json),
        ..Editor::default()
    };
    editor.diagnose();
    let shared = Rc::new(RefCell::new(Preferences::default()));
    let mut rt = rune::Runtime::new(
        (editor, shared),
        |(editor, shared), cx| {
            chrome::render(cx, true, None, |_| {
                crate::strings::with_locale("en", || {
                    let mut layers = Vec::new();
                    let body = editor.view(
                        &mut layers,
                        shared,
                        |s: &mut (Editor, Rc<RefCell<Preferences>>)| &mut s.0,
                    );
                    layout::with_overlays(body, layers)
                })
            })
        },
        (720.0, 900.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.02);
    let elements = rt.elements();
    let box_el = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("config-files-editor"))
        .expect("config-files-editor rendered");
    assert!(
        box_el.rect[3] >= 200.0,
        "config-files-editor must be a tall multiline editor, not a single line (height={})",
        box_el.rect[3]
    );
    let a11y = rt.accessibility_json().to_string();
    assert!(a11y.contains("config-files-selector-trigger"));
    assert!(a11y.contains("config-files-save"));
    assert!(a11y.contains("config-files-reload"));
    assert!(a11y.contains("claude-opus"));
}

#[test]
fn switching_and_reloading_a_dirty_config_require_consent() {
    let mut editor = Editor {
        active: Some(0),
        original: Some("{}".into()),
        draft: TextEdit::new("{/* draft */}"),
        ..Editor::default()
    };
    editor.choose(1);
    assert_eq!(editor.confirm.take(), Some(1));
    assert_eq!(editor.goal, None);
    assert!(editor.dirty());
    editor.choose(0);
    assert_eq!(editor.confirm.take(), Some(0));
    assert_eq!(editor.goal, None);
    editor.suspend();
    assert_eq!(editor.draft.text, "{/* draft */}");
}

#[test]
fn reauthentication_on_same_server_preserves_dirty_draft_and_different_profile_resets() {
    const VERSION: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    use serde_json::{Value, json};
    use std::{
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    platform::block_on(async {
        let saved_payload = Arc::new(Mutex::new(None::<String>));
        let saved_srv = saved_payload.clone();
        let server_id = Arc::new(Mutex::new("server-profile-a".to_owned()));
        let server_id_srv = server_id.clone();
        let swap_after_read_meta = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let swap_after_read_meta_srv = swap_after_read_meta.clone();
        let fail_put_once = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fail_put_once_srv = fail_put_once.clone();
        let fail_read_once = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let fail_read_once_srv = fail_read_once.clone();
        let alternate_path = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let alternate_path_srv = alternate_path.clone();
        let swap_on_put_ok = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let swap_on_put_ok_srv = swap_on_put_ok.clone();
        let swap_readback_match = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let swap_readback_match_srv = swap_readback_match.clone();
        let hold_put = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let hold_put_srv = hold_put.clone();
        let put_arrived = Arc::new(tokio::sync::Notify::new());
        let put_arrived_srv = put_arrived.clone();
        let put_release = Arc::new(tokio::sync::Notify::new());
        let put_release_srv = put_release.clone();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let saved_srv = saved_srv.clone();
                let server_id_srv = server_id_srv.clone();
                let swap_after_read_meta_srv = swap_after_read_meta_srv.clone();
                let fail_put_once_srv = fail_put_once_srv.clone();
                let fail_read_once_srv = fail_read_once_srv.clone();
                let alternate_path_srv = alternate_path_srv.clone();
                let swap_on_put_ok_srv = swap_on_put_ok_srv.clone();
                let swap_readback_match_srv = swap_readback_match_srv.clone();
                let hold_put_srv = hold_put_srv.clone();
                let put_arrived_srv = put_arrived_srv.clone();
                let put_release_srv = put_release_srv.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let header_end = loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
                    let content_len = head
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    while raw.len() < header_end + content_len {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        raw.extend_from_slice(&tmp[..n]);
                    }
                    let first = head.lines().next().unwrap_or_default();
                    let mut parts = first.split_whitespace();
                    let method = parts.next().unwrap_or_default();
                    let path = parts.next().unwrap_or_default();
                    let body = String::from_utf8_lossy(
                        &raw[header_end..header_end + content_len.min(raw.len() - header_end)],
                    );
                    let mut etag = format!("ETag: \"{VERSION}\"\r\n");
                    let (status, reply) = match (method, path) {
                        ("GET", "/api/meta") => (
                            "200 OK",
                            json!({
                                "apiContract": 1,
                                "serverId": server_id_srv.lock().unwrap().clone(),
                            })
                            .to_string(),
                        ),
                        ("GET", "/api/storage/config/ui")
                        | ("GET", "/api/storage/config/ui?authoritative=1") => {
                            ("200 OK", json!({"settings": {"locale": "en"}}).to_string())
                        }
                        ("GET", "/api/storage/state/ui")
                        | ("GET", "/api/storage/state/ui?authoritative=1") => {
                            ("200 OK", json!({}).to_string())
                        }
                        ("GET", "/api/config-files") => (
                            "200 OK",
                            json!([{
                                "id": "codenomad",
                                "label": "CodeNomad",
                                "path": "/tmp/config.yaml",
                                "language": "yaml"
                            }])
                            .to_string(),
                        ),
                        ("GET", "/api/config-files/codenomad/content")
                            if fail_read_once_srv.swap(false, Ordering::SeqCst) =>
                        {
                            ("500 Internal Server Error", String::new())
                        }
                        ("GET", "/api/config-files/codenomad/content") => {
                            let contents = if swap_readback_match_srv.swap(false, Ordering::SeqCst)
                            {
                                *server_id_srv.lock().unwrap() = "server-profile-b".to_owned();
                                "locale: uncertain\n".to_owned()
                            } else {
                                if swap_after_read_meta_srv.swap(false, Ordering::SeqCst) {
                                    *server_id_srv.lock().unwrap() = "server-profile-b".to_owned();
                                }
                                if *server_id_srv.lock().unwrap() == "server-profile-a" {
                                    saved_srv
                                        .lock()
                                        .unwrap()
                                        .clone()
                                        .unwrap_or_else(|| "locale: en\n".to_owned())
                                } else {
                                    "locale: foreign-b\n".to_owned()
                                }
                            };
                            let resolved_path = if alternate_path_srv.swap(false, Ordering::SeqCst)
                            {
                                "/other/config.yaml"
                            } else {
                                "/tmp/config.yaml"
                            };
                            let versioned = !contents.starts_with("locale: legacy");
                            let content_hash = versioned.then(|| {
                                codenomad_client::speech::sha256_bytes_hex(contents.as_bytes())
                            });
                            (
                                "200 OK",
                                json!({
                                     "id": "codenomad",
                                     "exists": true,
                                      "contents": contents,
                                      "version": versioned.then_some(VERSION),
                                      "path": resolved_path,
                                      "contentHash": content_hash,
                                })
                                .to_string(),
                            )
                        }
                        ("PUT", "/api/config-files/codenomad/content")
                            if body.contains("locale: partial-failure") =>
                        {
                            *saved_srv.lock().unwrap() = Some("locale: ".to_owned());
                            ("500 Internal Server Error", json!({
                                "code": "config_file_partial_write",
                                "error": "Save failed. The configuration file may be partially written.",
                            }).to_string())
                        }
                        ("PUT", "/api/config-files/codenomad/content") => {
                            if fail_put_once_srv.swap(false, Ordering::SeqCst) {
                                (
                                    "500 Internal Server Error",
                                    json!({"error": "uncertain"}).to_string(),
                                )
                            } else {
                                if swap_on_put_ok_srv.swap(false, Ordering::SeqCst) {
                                    *server_id_srv.lock().unwrap() = "server-profile-b".to_owned();
                                }
                                let parsed: Value = serde_json::from_str(&body).unwrap();
                                if parsed["contents"] == "locale: legacy-edited\n" {
                                    assert!(parsed.get("expectedVersion").is_none());
                                    etag.clear();
                                } else {
                                    assert_eq!(parsed["expectedVersion"], VERSION);
                                }
                                if saved_srv.lock().unwrap().as_deref()
                                    == Some("locale: external online\n")
                                {
                                    let reply = "HTTP/1.1 409 Conflict\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                                    let _ = stream.write_all(reply.as_bytes()).await;
                                    return;
                                }
                                *saved_srv.lock().unwrap() =
                                    parsed["contents"].as_str().map(str::to_owned);
                                if hold_put_srv.swap(false, Ordering::SeqCst) {
                                    put_arrived_srv.notify_one();
                                    put_release_srv.notified().await;
                                }
                                ("204 No Content", String::new())
                            }
                        }
                        _ => ("404 Not Found", json!({"error": "not found"}).to_string()),
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\n{etag}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                        reply.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });

        let wake: Waker = Arc::new(|| {});
        let backend_a = Backend::connect(&base, "").await.unwrap();
        backend_a.attest_server().await.unwrap();
        assert_eq!(backend_a.client.server_identity(), Some("server-profile-a"));

        let mut prefs = Preferences::default();
        prefs.main_wake = Some(wake.clone());
        prefs.bind(Some(backend_a));
        for _ in 0..100 {
            prefs.poll();
            if !prefs.transport_lost()
                && prefs
                    .saved(codenomad_client::settings::Owner::Config)
                    .is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!prefs.transport_lost());

        let mut editor = Editor::default();
        for _ in 0..100 {
            prefs.poll();
            editor.poll(&prefs, &wake, true);
            if editor.active == Some(0) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(editor.active, Some(0));
        editor.draft = TextEdit::new("locale: fr\n");
        assert!(editor.dirty());

        // Re-authenticate on the same server through full bind() + poll() revalidation:
        // draft stays read-only while transport_lost, then becomes saveable again.
        let backend_b = Backend::connect(&base, "").await.unwrap();
        backend_b.attest_server().await.unwrap();
        assert_ne!(
            backend_b.client_id,
            prefs.backend.as_ref().unwrap().client_id
        );
        prefs.bind(Some(backend_b));
        assert!(prefs.transport_lost());
        assert!(editor.poll(&prefs, &wake, true));
        assert!(!editor.can_write(&prefs));
        assert!(editor.dirty());
        assert_eq!(editor.draft.text, "locale: fr\n");
        for _ in 0..100 {
            prefs.poll();
            editor.poll(&prefs, &wake, true);
            if !prefs.transport_lost() && editor.can_write(&prefs) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!prefs.transport_lost());
        assert!(editor.can_write(&prefs));
        assert!(editor.dirty());
        assert_eq!(editor.draft.text, "locale: fr\n");

        editor.save(&prefs);
        assert!(editor.busy());
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.busy() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!editor.dirty());
        assert!(editor.saved_notice);
        assert_eq!(editor.notice, None);
        assert_eq!(
            saved_payload.lock().unwrap().as_deref(),
            Some("locale: fr\n")
        );

        // Advancing the authority stamp right after a save (while saved_notice is set) must
        // clear the toast and automatically reload a clean file rather than staying locked.
        *saved_payload.lock().unwrap() = Some("locale: it\n".to_owned());
        prefs.authority_handle().fetch_add(1, Ordering::SeqCst);
        assert!(!editor.can_write(&prefs));
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if editor.can_write(&prefs) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(editor.can_write(&prefs));
        assert!(!editor.saved_notice);
        assert_eq!(editor.draft.text, "locale: it\n");

        // An in-flight save whose PUT already arrived before authentication expires must
        // still drain when its reply arrives so busy() does not lock Preferences open.
        editor.draft = TextEdit::new("locale: es\n");
        assert!(editor.dirty());
        hold_put.store(true, Ordering::SeqCst);
        editor.save(&prefs);
        assert!(editor.busy());
        tokio::time::timeout(Duration::from_secs(2), put_arrived.notified())
            .await
            .expect("PUT should reach mock server before auth expires");
        prefs.require_authentication();
        assert!(!prefs.can_retry());
        put_release.notify_one();
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.busy() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!editor.busy());
        assert!(!editor.dirty());
        assert_eq!(
            saved_payload.lock().unwrap().as_deref(),
            Some("locale: es\n")
        );

        // Re-bind on the same server through full revalidation, then swap HTTP routing to
        // profile B without dropping SSE: a reload read must re-attest, revoke attestation,
        // and never overwrite profile A's editor with profile B's file contents.
        let backend_read_swap = Backend::connect(&base, "").await.unwrap();
        backend_read_swap.attest_server().await.unwrap();
        prefs.bind(Some(backend_read_swap.clone()));
        for _ in 0..100 {
            prefs.poll();
            editor.poll(&prefs, &wake, true);
            if !prefs.transport_lost() && editor.can_write(&prefs) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!prefs.transport_lost());
        assert!(editor.can_write(&prefs));
        *server_id.lock().unwrap() = "server-profile-b".to_owned();
        editor.reload(0);
        editor.poll(&prefs, &wake, true);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if editor.read.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(backend_read_swap.client.attestation_revoked());
        assert!(!editor.can_write(&prefs));
        assert_ne!(editor.draft.text, "locale: foreign-b\n");
        assert_eq!(editor.draft.text, "locale: es\n");

        // Also test switching HTTP routing AFTER the pre-read /api/meta returns profile A
        // and before content is served: post-read re-attestation must reject profile B's
        // content before publication.
        *server_id.lock().unwrap() = "server-profile-a".to_owned();
        let backend_post_swap = Backend::connect(&base, "").await.unwrap();
        backend_post_swap.attest_server().await.unwrap();
        prefs.bind(Some(backend_post_swap.clone()));
        for _ in 0..100 {
            prefs.poll();
            editor.poll(&prefs, &wake, true);
            if !prefs.transport_lost() && editor.can_write(&prefs) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!prefs.transport_lost());
        assert!(editor.can_write(&prefs));
        swap_after_read_meta.store(true, Ordering::SeqCst);
        editor.reload(0);
        editor.poll(&prefs, &wake, true);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if editor.read.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(backend_post_swap.client.attestation_revoked());
        assert!(!editor.can_write(&prefs));
        assert_ne!(editor.draft.text, "locale: foreign-b\n");
        assert_eq!(editor.draft.text, "locale: es\n");

        // Restore profile A, re-bind through full revalidation, then swap HTTP routing to
        // profile B without dropping SSE before save(): save() must re-attest live HTTP
        // routing, revoke attestation, and never send the PUT to profile B.
        *server_id.lock().unwrap() = "server-profile-a".to_owned();
        let backend_reauth = Backend::connect(&base, "").await.unwrap();
        backend_reauth.attest_server().await.unwrap();
        prefs.bind(Some(backend_reauth.clone()));
        for _ in 0..100 {
            prefs.poll();
            editor.poll(&prefs, &wake, true);
            if !prefs.transport_lost() && editor.can_write(&prefs) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!prefs.transport_lost());
        assert!(editor.can_write(&prefs));
        editor.draft = TextEdit::new("locale: it\n");
        assert!(editor.dirty());
        *saved_payload.lock().unwrap() = None;
        *server_id.lock().unwrap() = "server-profile-b".to_owned();
        editor.save(&prefs);
        assert!(editor.busy());
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.busy() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(backend_reauth.client.attestation_revoked());
        assert!(!editor.can_write(&prefs));
        assert_eq!(saved_payload.lock().unwrap().as_deref(), None);
        assert!(editor.dirty());
        assert_eq!(editor.draft.text, "locale: it\n");
        // Subsequent save attempts while revoked are refused synchronously.
        editor.save(&prefs);
        assert!(!editor.busy());
        assert_eq!(saved_payload.lock().unwrap().as_deref(), None);

        // Uncertain PUT followed by HTTP swap to profile B between readback /api/meta and
        // GET content: even when profile B serves identical content, post-readback
        // re-attestation must reject confirmation and keep the draft dirty.
        *server_id.lock().unwrap() = "server-profile-a".to_owned();
        *saved_payload.lock().unwrap() = Some("locale: es\n".to_owned());
        let backend_readback_swap = Backend::connect(&base, "").await.unwrap();
        backend_readback_swap.attest_server().await.unwrap();
        prefs.bind(Some(backend_readback_swap.clone()));
        for _ in 0..100 {
            prefs.poll();
            editor.poll(&prefs, &wake, true);
            if !prefs.transport_lost() && editor.can_write(&prefs) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!prefs.transport_lost());
        assert!(editor.can_write(&prefs));
        editor.draft = TextEdit::new("locale: uncertain\n");
        assert!(editor.dirty());
        fail_put_once.store(true, Ordering::SeqCst);
        swap_readback_match.store(true, Ordering::SeqCst);
        editor.save(&prefs);
        assert!(editor.busy());
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.busy() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(backend_readback_swap.client.attestation_revoked());
        assert!(!editor.can_write(&prefs));
        assert!(editor.dirty());
        assert_eq!(editor.draft.text, "locale: uncertain\n");

        // Swap to profile B AFTER pre-write /api/meta and BEFORE PUT completes with 204:
        // post-write re-attestation must revoke attestation and keep the draft dirty so
        // profile B's 204 cannot confirm the draft as saved on profile A.
        *server_id.lock().unwrap() = "server-profile-a".to_owned();
        let backend_put_swap = Backend::connect(&base, "").await.unwrap();
        backend_put_swap.attest_server().await.unwrap();
        prefs.bind(Some(backend_put_swap.clone()));
        for _ in 0..100 {
            prefs.poll();
            editor.poll(&prefs, &wake, true);
            if !prefs.transport_lost() && editor.can_write(&prefs) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!prefs.transport_lost());
        assert!(editor.can_write(&prefs));
        editor.draft = TextEdit::new("locale: post-put-swap\n");
        assert!(editor.dirty());
        swap_on_put_ok.store(true, Ordering::SeqCst);
        editor.save(&prefs);
        assert!(editor.busy());
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.busy() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(backend_put_swap.client.attestation_revoked());
        assert!(!editor.can_write(&prefs));
        assert!(editor.dirty());
        assert_eq!(editor.draft.text, "locale: post-put-swap\n");

        // External disk change during disconnect on same server: re-authentication must
        // re-read without discarding the dirty draft, report conflict, block PUT, and allow
        // explicit reload to recover.
        *server_id.lock().unwrap() = "server-profile-a".to_owned();
        *saved_payload.lock().unwrap() = Some("locale: external\n".to_owned());
        let backend_conflict = Backend::connect(&base, "").await.unwrap();
        backend_conflict.attest_server().await.unwrap();
        prefs.bind(Some(backend_conflict));
        for _ in 0..100 {
            prefs.poll();
            editor.poll(&prefs, &wake, true);
            if !prefs.transport_lost() && !editor.reverify && editor.read.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!prefs.transport_lost());
        assert!(editor.conflict);
        assert!(!editor.can_write(&prefs));
        assert!(editor.dirty());
        assert_eq!(editor.draft.text, "locale: post-put-swap\n");
        editor.save(&prefs);
        assert!(!editor.busy());
        assert_eq!(
            saved_payload.lock().unwrap().as_deref(),
            Some("locale: external\n")
        );
        editor.reload(0);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.conflict && editor.read.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!editor.conflict);
        assert!(editor.can_write(&prefs));
        assert_eq!(editor.draft.text, "locale: external\n");

        // Same-client authority generation advance on a clean file: can_write must turn false
        // immediately and polling must reload the updated disk baseline before any edit/save.
        *saved_payload.lock().unwrap() = Some("locale: after-drop\n".to_owned());
        prefs.authority_handle().fetch_add(1, Ordering::SeqCst);
        assert!(!editor.can_write(&prefs));
        for _ in 0..100 {
            prefs.poll();
            editor.poll(&prefs, &wake, true);
            if editor.can_write(&prefs) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(editor.can_write(&prefs));
        assert_eq!(editor.draft.text, "locale: after-drop\n");

        // A confirmed read after reconnect advances the baseline and keeps a newer draft.
        editor.draft = TextEdit::new("locale: saved-before-reconnect\n");
        *saved_payload.lock().unwrap() = Some(editor.draft.text.clone());
        fail_put_once.store(true, Ordering::SeqCst);
        fail_read_once.store(true, Ordering::SeqCst);
        editor.save(&prefs);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.busy() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(editor.has_unconfirmed_write());
        editor.draft = TextEdit::new("locale: after-drop\n");
        assert!(!editor.dirty());
        prefs.authority_handle().fetch_add(1, Ordering::SeqCst);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.reverify && editor.read.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!editor.has_unconfirmed_write());
        assert!(editor.can_write(&prefs) && editor.dirty());
        assert_eq!(
            editor.original.as_deref(),
            Some("locale: saved-before-reconnect\n")
        );
        assert_eq!(editor.draft.text, "locale: after-drop\n");

        // Matching bytes at a different directory cannot confirm an uncertain save.
        editor.draft = TextEdit::new("locale: elsewhere\n");
        *saved_payload.lock().unwrap() = Some(editor.draft.text.clone());
        fail_put_once.store(true, Ordering::SeqCst);
        alternate_path.store(true, Ordering::SeqCst);
        editor.save(&prefs);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.busy() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(editor.conflict && editor.dirty());
        assert_eq!(editor.draft.text, "locale: elsewhere\n");
        assert!(editor.has_unconfirmed_write());
        prefs.authority_handle().fetch_add(1, Ordering::SeqCst);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.reverify && editor.read.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(!editor.has_unconfirmed_write() && !editor.conflict);
        assert!(!editor.dirty() && editor.saved_notice);
        *saved_payload.lock().unwrap() = Some("locale: after-drop\n".to_owned());
        editor.reload(0);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if editor.can_write(&prefs) && editor.read.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(editor.can_write(&prefs));

        *saved_payload.lock().unwrap() = Some("locale: external online\n".to_owned());
        editor.draft = TextEdit::new("locale: dirty online\n");
        editor.save(&prefs);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.busy() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(editor.conflict && editor.dirty());
        assert!(!editor.can_write(&prefs));
        assert_eq!(editor.draft.text, "locale: dirty online\n");
        assert_eq!(
            saved_payload.lock().unwrap().as_deref(),
            Some("locale: external online\n")
        );

        editor.reload(0);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if editor.can_write(&prefs) && editor.read.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(editor.can_write(&prefs));
        editor.draft = TextEdit::new("locale: partial-failure\n");
        editor.save(&prefs);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.busy() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(editor.has_unconfirmed_write() && editor.dirty());
        assert_eq!(
            editor.notice,
            Some("settings.configFiles.errors.partialWrite")
        );
        assert_eq!(editor.draft.text, "locale: partial-failure\n");
        assert_eq!(saved_payload.lock().unwrap().as_deref(), Some("locale: "));

        *saved_payload.lock().unwrap() = Some("locale: legacy\n".to_owned());
        editor.reload(0);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if editor.can_write(&prefs) && editor.read.is_none() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(editor.version, None);
        assert!(editor.can_write(&prefs));
        editor.draft = TextEdit::new("locale: legacy-edited\n");
        editor.save(&prefs);
        for _ in 0..100 {
            editor.poll(&prefs, &wake, true);
            if !editor.busy() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(editor.saved_notice && !editor.dirty());
        assert_eq!(
            saved_payload.lock().unwrap().as_deref(),
            Some("locale: legacy-edited\n")
        );

        editor.draft = TextEdit::new("locale: dirty-before-profile-b\n");
        assert!(editor.dirty());

        // Connecting to a different server profile on the same address must reset the draft.
        *server_id.lock().unwrap() = "server-profile-b".to_owned();
        let backend_c = Backend::connect(&base, "").await.unwrap();
        backend_c.attest_server().await.unwrap();
        prefs.bind(Some(backend_c));
        assert!(editor.poll(&prefs, &wake, true));
        assert!(!editor.dirty());
        assert!(editor.draft.text.is_empty());
    });
}
