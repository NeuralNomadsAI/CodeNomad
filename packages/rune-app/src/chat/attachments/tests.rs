use super::*;
use crate::{Phase, history, init};
use rune::{Env, Runtime};
use serde_json::json;

const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAECAYAAACzzX7wAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAEklEQVQImWNQSFjwHx9moL0CAFNzQ+EMxFw9AAAAAElFTkSuQmCC";

#[cfg(not(target_arch = "wasm32"))]
fn child_report(
    backend: Option<&Backend>,
    mut earlier: Vec<history::Row>,
) -> (Runtime<State>, std::rc::Rc<()>, String) {
    use crate::chat::{actions::Display, tools::tool_key};

    let mut s = init();
    s.phase = Phase::Ready;
    if let Some(backend) = backend {
        s.attachments.bind(backend.clone());
        s.transcript_display.children.bind(backend.clone());
    }
    let parent = history::decode_message(&json!({
        "id":"parent","type":"assistant","time":{"completed":1},"content":[{
            "type":"tool","id":"launch","name":"subagent","state":{
                "status":"completed","metadata":{"sessionID":"child","status":"running"}
            }
        }]
    }))
    .unwrap();
    s.messages.push(parent.into());
    let mut page = report_page();
    earlier.append(&mut page.rows);
    page.rows = earlier;
    let lease = s.transcript_display.children.install("child", page);
    assert!(s.transcript_display.children.poll());
    let task = tool_key("parent", "launch");
    let step = tool_key(&format!("{task}-task-steps-child:child:msg"), "read");
    Display::set_expanded(&mut s, &task, true);
    Display::set_expanded(&mut s, &step, true);
    let mut rt = Runtime::new(s, crate::view, (1100.0, 900.0), Env::new(false, 1.0));
    for _ in 0..8 {
        rt.frame(1.0 / 60.0);
    }
    (rt, lease, step)
}

#[cfg(not(target_arch = "wasm32"))]
fn report_page() -> history::Page {
    history::decode(json!({
        "status":"window","latest":true,"messages":[{
            "id":"msg","type":"assistant","time":{"completed":1},"content":[{
                "type":"tool","id":"read","name":"read","state":{
                    "status":"completed","content":[{"type":"file","name":"report.txt",
                        "mime":"text/plain","uri":"data:text/plain;base64,b2s="}]
                }
            }]
        }]
    }))
    .unwrap()
}

#[cfg(not(target_arch = "wasm32"))]
fn click_report(rt: &mut Runtime<State>, step: &str) {
    let (x, y) = rt.find(&format!("download-{step}-file-0")).unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.transcript_display.expanded(step, false));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_chat_download_from_expanded_child_tool_reads_the_selected_file() {
    let (mut rt, _lease, step) = child_report(None, vec![]);
    click_report(&mut rt, &step);
    let request = rt
        .state
        .attachments
        .pending
        .as_ref()
        .expect("child file download");
    assert_eq!(request.name, "report.txt");
    let bytes = platform::block_on(crate::files::test_http::wait(request.result.recv()))
        .unwrap()
        .unwrap();
    assert_eq!(bytes.as_slice(), b"ok");

    let source = request.source.clone();
    rt.state.transcript_display.children.clear();
    assert!(poll(&mut rt.state, &mut Tx::default()));
    assert!(rt.state.attachments.pending.is_none());
    Reader::request_source(&mut rt.state, source, "report.txt");
    assert!(rt.state.attachments.pending.is_none());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_chat_retained_child_report_survives_unrelated_image_path_overflow() {
    // The latest 200 steps keep the report, dropping nine images with >32 KiB of paths.
    let earlier = (0..208)
        .map(|i| {
            let mut state = json!({"status":"completed"});
            if i < 9 {
                state["input"] = json!({"filePath":format!("/tmp/{}/{i}.png", "a".repeat(3800))});
                state["content"] = json!([{"type":"file","mime":"image/png",
                    "uri":format!("data:image/png;base64,{PNG}")}]);
            }
            history::decode_message(&json!({
                "id":format!("msg-{i}"), "type":"assistant", "time":{"completed":1},
                "content":[{"type":"tool","id":format!("read-{i}"),"name":"read","state":state}]
            }))
            .unwrap()
            .into()
        })
        .collect();
    let (mut rt, _lease, step) = child_report(None, earlier);
    click_report(&mut rt, &step);
    let request = rt
        .state
        .attachments
        .pending
        .as_ref()
        .expect("retained child report");
    assert_eq!(request.name, "report.txt");
    let bytes = platform::block_on(crate::files::test_http::wait(request.result.recv()))
        .unwrap()
        .unwrap();
    assert_eq!(bytes.as_slice(), b"ok");
}

#[cfg(not(target_arch = "wasm32"))]
async fn revoke_child(http: &crate::files::test_http::Http) {
    use crate::files::test_http::wait;
    use codenomad_client::stream;

    // Observe the real relay without polling the UI's child snapshot.
    let (dirty, witness) = http.backend.watch_child("child").unwrap();
    let (out, _incoming) = bounded(16);
    let stream = Arc::new(stream::State::default());
    stream::start(http.backend.clone(), 1, out, stream.clone());
    let mut events = http.accept().await;
    assert!(events.header.starts_with("GET /api/events?"));
    events.send_open(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
        b"data: {\"type\":\"instance.event\",\"instanceId\":\"owned\",\"event\":{\"type\":\"session.revert.staged\",\"data\":{\"sessionID\":\"child\"}}}\n\n",
    ).await;
    wait(async {
        while witness.revocation_gen() == 0 {
            dirty.recv().await.unwrap();
        }
    })
    .await;
    stream.cancel();
}

#[cfg(not(target_arch = "wasm32"))]
async fn wait_for_report(s: &State) {
    let request = s.attachments.pending.as_ref().expect("child file download");
    assert_eq!(request.name, "report.txt");
    crate::files::test_http::wait(async {
        while request.result.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await;
}

#[cfg(not(target_arch = "wasm32"))]
async fn child_report_ready(backend: &Backend) -> (Runtime<State>, std::rc::Rc<()>) {
    let (mut rt, lease, step) = child_report(Some(backend), vec![]);
    click_report(&mut rt, &step);
    wait_for_report(&rt.state).await;
    (rt, lease)
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_chat_child_demotion_keeps_the_mounted_file_until_revocation() {
    platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let (mut rt, _lease, step) = child_report(Some(&http.backend), vec![]);
        let s = &mut rt.state;
        s.transcript_display
            .children
            .fixture_demote_settled(&s.wake);
        click_report(&mut rt, &step);
        wait_for_report(&rt.state).await;
        assert!(poll(&mut rt.state, &mut Tx::default()));
        let token = rt.state.attachments.active_save.as_ref().unwrap().0;
        assert!(Reader::confirm_save_dialog(&mut rt.state, token));
        revoke_child(&http).await;
        assert!(!Reader::confirm_save_dialog(&mut rt.state, token));
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_chat_child_demotion_never_restores_a_revoked_file() {
    platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let (mut rt, _lease, step) = child_report(Some(&http.backend), vec![]);
        revoke_child(&http).await;
        let s = &mut rt.state;
        s.transcript_display
            .children
            .fixture_demote_settled(&s.wake);
        click_report(&mut rt, &step);
        assert!(rt.state.attachments.pending.is_none());
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_chat_child_revocation_before_click_rejects_the_mounted_file() {
    platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let (mut rt, _lease, step) = child_report(Some(&http.backend), vec![]);
        revoke_child(&http).await;
        click_report(&mut rt, &step);
        assert!(rt.state.attachments.pending.is_none());
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_chat_child_revocation_discards_ready_bytes_before_snapshot_refresh() {
    platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let (mut rt, _lease) = child_report_ready(&http.backend).await;
        revoke_child(&http).await;
        assert!(poll(&mut rt.state, &mut Tx::default()));
        assert!(rt.state.attachments.pending.is_none());
        assert!(!rt.state.attachments.saving, "revoked bytes reached save");
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_chat_child_revocation_refuses_save_before_snapshot_refresh() {
    platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let (mut rt, _lease) = child_report_ready(&http.backend).await;
        assert!(poll(&mut rt.state, &mut Tx::default()));
        let token = rt.state.attachments.active_save.as_ref().unwrap().0;
        revoke_child(&http).await;
        assert!(!Reader::confirm_save_dialog(&mut rt.state, token));
        assert!(!rt.state.attachments.saving);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn audit_chat_child_reverification_does_not_restore_an_old_export() {
    platform::block_on(async {
        let http = crate::files::test_http::Http::new().await;
        let (mut rt, _lease) = child_report_ready(&http.backend).await;
        assert!(poll(&mut rt.state, &mut Tx::default()));
        let token = rt.state.attachments.active_save.as_ref().unwrap().0;
        revoke_child(&http).await;
        let children = &mut rt.state.transcript_display.children;
        let _new_lease = children.install("child", report_page());
        assert!(children.poll());
        assert!(!Reader::confirm_save_dialog(&mut rt.state, token));
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn inline_image_attachment_downloads_without_reference_while_file_and_invalid_stay_excluded() {
    let user = history::decode_message(&json!({
        "id":"m1","type":"user","text":"Attachments",
        "files":[
            {"name":"Inline.png","mime":"image/png","source":{"type":"inline"},"data":PNG},
            {"name":"Local.png","mime":"image/png","source":{"type":"uri","uri":"file:///local.png"}},
            {"name":"Bad.png","mime":"image/png","source":{"type":"inline"},"data":"PRIVATE-BYTES"},
            {"name":"Notes.txt","mime":"text/plain","source":{"type":"uri","uri":"file:///notes.txt"}}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![user.into()];
    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (960.0, 900.0),
        Env::new(false, 1.0),
    );
    rt.frame(0.0);
    assert!(rt.find("download-m1-file-0").is_some());
    assert!(rt.find("download-m1-file-1").is_none());
    assert!(rt.find("download-m1-file-2").is_none());
    assert!(rt.find("download-m1-file-3").is_none());

    // Trigger explicit download without any bound backend.
    let (x, y) = rt.find("download-m1-file-0").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    loop {
        let mut done = false;
        rt.update(|s, tx| {
            if poll(s, tx) {
                tx.instant();
            }
            done = s.attachments.saving;
        });
        rt.frame(1.0 / 60.0);
        if done {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
        std::thread::yield_now();
    }
    rt.update(|s, _| {
        assert!(s.attachments.saving);
        assert!(!s.attachments.error);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn admitted_http_image_attachment_downloads_and_enforces_passive_raster_admission() {
    use crate::files::test_http::Http;
    use base64::{Engine, engine::general_purpose::STANDARD};

    let png_bytes = STANDARD.decode(PNG).unwrap();
    crate::platform::block_on(async {
        let http = Http::new().await;
        let base = http.backend.base.trim_end_matches('/');
        let ok_url = format!("{base}/ok.png");
        let bad_url = format!("{base}/bad.png");
        let user = history::decode_message(&json!({
            "id":"m2","type":"user","text":"Remote attachments",
            "files":[
                {"name":"Remote.png","mime":"image/png","source":{"type":"uri","uri":ok_url}},
                {"name":"Html.png","mime":"image/png","source":{"type":"uri","uri":bad_url}},
                {"name":"Deferred.txt","mime":"text/plain","source":{"type":"deferred","sha256":"a".repeat(64)}}
            ]
        }))
        .unwrap();
        let mut state = init();
        state.phase = Phase::Ready;
        state.messages = vec![user.into()];
        let crate::content::Part::File(ok_file) = &state.messages[0].parts[0] else {
            panic!("missing ok file")
        };
        let crate::content::Part::File(bad_file) = &state.messages[0].parts[1] else {
            panic!("missing bad file")
        };
        let crate::content::Part::File(deferred_file) = &state.messages[0].parts[2] else {
            panic!("missing deferred file")
        };
        let ok_source = download_source(ok_file).expect("admitted http source");
        let bad_source = download_source(bad_file).expect("admitted http source");
        let deferred_source = download_source(deferred_file).expect("deferred reference");
        assert!(!ok_source.needs_backend());
        assert!(deferred_source.needs_backend());
        assert!(state.attachments.available_for(&ok_source));
        assert!(!state.attachments.available_for(&deferred_source));

        // Valid PNG over HTTP without CORS headers downloads cleanly.
        Reader::request_source(&mut state, ok_source, "Remote.png");
        let request = http.accept().await;
        assert!(request.header.starts_with("GET /ok.png "));
        assert!(!request.header.to_ascii_lowercase().contains("referer:"));
        request
            .send(
                &format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    png_bytes.len()
                ),
                &png_bytes,
            )
            .await;
        let received = state
            .attachments
            .pending
            .as_ref()
            .unwrap()
            .result
            .recv()
            .await
            .unwrap()
            .unwrap();
        assert_eq!(received.as_slice(), png_bytes.as_slice());
        state.attachments.cancel();

        // Active HTML payload disguised as image/png is rejected by passive_raster admission.
        Reader::request_source(&mut state, bad_source, "Html.png");
        let request = http.accept().await;
        assert!(request.header.starts_with("GET /bad.png "));
        let html = b"<!doctype html><script>alert(1)</script>";
        request
            .send(
                &format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    html.len()
                ),
                html,
            )
            .await;
        let result = state
            .attachments
            .pending
            .as_ref()
            .unwrap()
            .result
            .recv()
            .await
            .unwrap();
        assert!(result.is_err());
        http.quiet().await;
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn evicting_message_cancels_pending_admitted_download() {
    let user = history::decode_message(&json!({
        "id":"m3","type":"user","text":"Evict",
        "files":[
            {"name":"Inline.png","mime":"image/png","source":{"type":"inline"},"data":PNG}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![user.into()];
    let crate::content::Part::File(file) = &state.messages[0].parts[0] else {
        panic!("missing file")
    };
    let source = download_source(file).expect("inline source");
    Reader::request_source(&mut state, source, "Inline.png");
    assert!(state.attachments.pending.is_some());
    state.messages.clear();

    let mut rt = Runtime::new(
        state,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (640.0, 480.0),
        Env::new(false, 1.0),
    );
    rt.update(|s, tx| {
        assert!(poll(s, tx));
        assert!(s.attachments.pending.is_none());
        assert!(!s.attachments.saving);
        assert!(!s.attachments.error);
    });
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn stale_save_dialog_after_cancel_or_message_eviction_does_not_write() {
    let user = history::decode_message(&json!({
        "id":"m4","type":"user","text":"Save dialog",
        "files":[
            {"name":"Inline.png","mime":"image/png","source":{"type":"inline"},"data":PNG}
        ]
    }))
    .unwrap();
    let mut state = init();
    state.phase = Phase::Ready;
    state.messages = vec![user.into()];
    let crate::content::Part::File(file) = &state.messages[0].parts[0] else {
        panic!("missing file")
    };
    let source = download_source(file).expect("inline source");

    // 1. Cancel invalidates the active save dialog token.
    let stale_token = state.attachments.begin_save(source.clone());
    state.attachments.cancel();
    assert!(!Reader::confirm_save_dialog(&mut state, stale_token));

    // 2. Evicting the message while the dialog is open refuses commit and clears saving.
    let evicted_token = state.attachments.begin_save(source.clone());
    state.messages.clear();
    assert!(!Reader::confirm_save_dialog(&mut state, evicted_token));
    assert!(!state.attachments.saving);

    // 3. Dismissing a stale dialog does not clobber a newer active save.
    let fresh_user = history::decode_message(&json!({
        "id":"m4","type":"user","text":"Save dialog",
        "files":[
            {"name":"Inline.png","mime":"image/png","source":{"type":"inline"},"data":PNG}
        ]
    }))
    .unwrap();
    state.messages = vec![fresh_user.into()];
    let fresh_token = state.attachments.begin_save(source);
    Reader::dismiss_save_dialog(&mut state, stale_token, true);
    assert!(state.attachments.saving);
    assert!(!state.attachments.error);
    assert!(Reader::confirm_save_dialog(&mut state, fresh_token));

    // 4. Transient offline/disconnect preserves an already-fetched open save dialog.
    state.attachments.offline();
    assert!(state.attachments.saving);
    assert!(Reader::confirm_save_dialog(&mut state, fresh_token));
}
