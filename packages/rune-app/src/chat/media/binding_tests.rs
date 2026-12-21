#![cfg(not(target_arch = "wasm32"))]

use super::attachment_chip;
use crate::{
    Phase, Screen, State,
    backend::Backend,
    chat::events::poll_chat,
    content::{PictureSource, Reference},
    files::test_http::Http,
    history, init,
    launcher::{Launcher, fixture_pending_selection},
    transport::Event,
    view,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use codenomad_client::{Sender, bounded, runtime::until_closed, transport::WorkspaceEvent};
use rune::{Cx, El, Env, Runtime};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const TINY_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAECAYAAACzzX7wAAAACXBIWXMAAAPoAAAD6AG1e1JrAAAAEklEQVQImWNQSFjwHx9moL0CAFNzQ+EMxFw9AAAAAElFTkSuQmCC";
const SESSION_ACTIVE: &str = "ses_short";
const SESSION_PREV: &str = "ses_prev";

struct FixtureServer {
    backend: Backend,
    reads: Arc<Mutex<Vec<String>>>,
    _live: codenomad_client::Receiver<()>,
}

async fn start_attachment_server(allowed_paths: Vec<String>) -> FixtureServer {
    start_attachment_server_with_id(allowed_paths, "fixture-server").await
}

async fn start_attachment_server_with_id(
    allowed_paths: Vec<String>,
    server_id: &str,
) -> FixtureServer {
    let http = Http::new().await;
    let backend = http.backend.clone();
    let reads = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&reads);
    let server_id = server_id.to_owned();
    let png = Arc::new(STANDARD.decode(TINY_PNG_B64).expect("fixture png"));
    let (hold, live) = bounded::<()>(1);
    crate::platform::spawn(async move {
        while let Some(socket) = until_closed(&hold, http.accept_socket()).await {
            let hold = hold.clone();
            let recorded = Arc::clone(&recorded);
            let allowed = allowed_paths.clone();
            let server_id = server_id.clone();
            let png = Arc::clone(&png);
            crate::platform::spawn(async move {
                let Some(req) = Http::read_until_closed(socket, &hold).await else {
                    return;
                };
                let target = req
                    .header
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .and_then(|raw| raw.split('?').next())
                    .unwrap_or("")
                    .to_owned();
                if target == "/api/meta" {
                    let _ = req
                        .try_reply(200, json!({"apiContract": 1, "serverId": server_id}))
                        .await;
                    return;
                }
                if target.starts_with("/api/workspaces/owned/session-attachment/") {
                    recorded.lock().unwrap().push(target.clone());
                    if allowed.iter().any(|path| path == &target) {
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            png.len()
                        );
                        req.send(&header, &png).await;
                        return;
                    }
                }
                // Auxiliary Event::Connected requests (agent/settings/status) settle cleanly on 404.
                let _ = req.try_reply(404, json!({})).await;
            });
        }
    });
    FixtureServer {
        backend,
        reads,
        _live: live,
    }
}

fn sha(ch: char) -> String {
    std::iter::repeat_n(ch, 64).collect()
}

fn attachment_path(session: &str, message: &str, ordinal: usize, digest: &str) -> String {
    format!("/api/workspaces/owned/session-attachment/{session}/{message}/{ordinal}/{digest}")
}

fn user_with_deferred_pngs(id: &str, files: &[(&str, &str)]) -> crate::history::Row {
    let entries: Vec<_> = files
        .iter()
        .map(|(name, digest)| {
            json!({
                "name": name,
                "mime": "image/png",
                "source": { "type": "deferred", "sha256": digest },
            })
        })
        .collect();
    history::decode_message(&json!({
        "id": id,
        "type": "user",
        "text": format!("Message {id}"),
        "files": entries,
    }))
    .expect("user message with deferred pngs")
    .into()
}

fn prehydrated_messages(sha_a: &str, sha_b: &str, sha_off: &str) -> Vec<crate::history::Row> {
    let mut rows = Vec::with_capacity(30);
    rows.push(user_with_deferred_pngs(
        "m_offscreen",
        &[("off.png", sha_off)],
    ));
    for i in 0..28 {
        rows.push(
            history::decode_message(&json!({
                "id": format!("filler-{i:02}"),
                "type": "assistant",
                "time": { "completed": 1 },
                "content": [{ "type": "text", "text": "Filler paragraph line.\n".repeat(4) }],
            }))
            .expect("filler row")
            .into(),
        );
    }
    rows.push(user_with_deferred_pngs(
        "m_visible",
        &[("alpha.png", sha_a), ("beta.png", sha_b)],
    ));
    rows
}

fn build_chat_runtime(
    base_backend: &Backend,
    previous_session: Option<&str>,
    messages: Vec<crate::history::Row>,
) -> (Runtime<State>, Sender<Event>, Backend) {
    let mut target = base_backend.clone();
    target.session = SESSION_ACTIVE.into();
    let (events_tx, incoming_rx) = bounded(16);
    let mut s = init();
    s.phase = Phase::Ready;
    if let Some(prev) = previous_session {
        let mut stale = base_backend.clone();
        stale.session = prev.into();
        s.transcript_display
            .bind(&stale.base, &stale.workspace, &stale.session);
        s.transcript_display.pictures.bind(stale);
    }
    s.transcript_display
        .bind(&target.base, &target.workspace, &target.session);
    s.messages = messages;
    s.incoming = Some(incoming_rx);
    s.show_chat();
    let rt = Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || view(s, cx)),
        (960.0, 500.0),
        Env::new(false, 1.0),
    );
    (rt, events_tx, target)
}

fn has_both_visible_enlarge_buttons(rt: &Runtime<State>) -> bool {
    let keys: Vec<String> = rt
        .elements()
        .into_iter()
        .filter_map(|el| el.key)
        .filter(|key| key.ends_with("-enlarge"))
        .collect();
    keys.iter()
        .any(|key| key.starts_with("m_visible-file-0-image-"))
        && keys
            .iter()
            .any(|key| key.starts_with("m_visible-file-1-image-"))
}

fn has_any_enlarge_button(rt: &Runtime<State>) -> bool {
    rt.elements()
        .into_iter()
        .filter_map(|el| el.key)
        .any(|key| key.ends_with("-enlarge"))
}

fn has_both_mounted_chips(rt: &Runtime<State>) -> bool {
    let keys: Vec<String> = rt
        .elements()
        .into_iter()
        .filter_map(|el| el.key)
        .filter(|key| !key.ends_with("-enlarge"))
        .collect();
    keys.iter()
        .any(|key| key.starts_with("m_visible-file-0-image-"))
        && keys
            .iter()
            .any(|key| key.starts_with("m_visible-file-1-image-"))
}

async fn drive_until_both_enlarge(rt: &mut Runtime<State>) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        rt.update(|s, tx| {
            if poll_chat(s, 16) {
                tx.instant();
            }
        });
        rt.frame(1.0 / 60.0);
        if has_both_visible_enlarge_buttons(rt) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "visible attachments never produced both -enlarge buttons without scrolling"
        );
        tokio::task::yield_now().await;
    }
    for _ in 0..4 {
        rt.update_if(|s, _| poll_chat(s, 16));
        rt.frame(1.0 / 60.0);
    }
    tokio::time::sleep(Duration::from_millis(60)).await;
}

fn assert_only_two_visible_reads(reads: &[String], expected_a: &str, expected_b: &str) {
    assert!(
        reads
            .iter()
            .all(|path| !path.contains(&format!("/{SESSION_PREV}/"))),
        "stale previous-session attachment read observed: {reads:?}"
    );
    assert!(
        reads.iter().all(|path| !path.contains("/m_offscreen/")),
        "off-screen attachment read observed: {reads:?}"
    );
    assert!(
        reads.iter().any(|path| path == expected_a) && reads.iter().any(|path| path == expected_b),
        "expected both visible session-attachment reads, got: {reads:?}"
    );
    assert_eq!(
        reads.len(),
        2,
        "expected exactly 2 session-attachment reads, got: {reads:?}"
    );
}

#[test]
fn prefetched_visible_attachments_load_when_connected_precedes_queued_visibility() {
    crate::platform::block_on(async {
        let (sha_a, sha_b, sha_off) = (sha('a'), sha('b'), sha('c'));
        let expected_a = attachment_path(SESSION_ACTIVE, "m_visible", 0, &sha_a);
        let expected_b = attachment_path(SESSION_ACTIVE, "m_visible", 1, &sha_b);
        let server = start_attachment_server(vec![expected_a.clone(), expected_b.clone()]).await;
        let (mut rt, events_tx, target) = build_chat_runtime(
            &server.backend,
            None,
            prehydrated_messages(&sha_a, &sha_b, &sha_off),
        );

        // Frame 1 paints the pre-hydrated window and queues Action::Visible(true) before Connected.
        rt.frame(0.0);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(
            server.reads.lock().unwrap().is_empty(),
            "no session-attachment read may occur before Event::Connected"
        );

        // Ordering A: Event::Connected runs poll_chat (renew_scope + pictures.bind) before the
        // queued Action::Visible(true) from frame 1 is dispatched on frame 2.
        events_tx.try_send(Event::Connected(target)).unwrap();
        rt.update(|s, tx| {
            if poll_chat(s, 16) {
                tx.instant();
            }
        });
        drive_until_both_enlarge(&mut rt).await;

        let reads = server.reads.lock().unwrap().clone();
        assert_only_two_visible_reads(&reads, &expected_a, &expected_b);
    });
}

#[test]
fn prefetched_visible_attachments_rearm_after_visible_ran_before_connected_without_stale_reads() {
    crate::platform::block_on(async {
        let (sha_a, sha_b, sha_off) = (sha('a'), sha('b'), sha('c'));
        let expected_a = attachment_path(SESSION_ACTIVE, "m_visible", 0, &sha_a);
        let expected_b = attachment_path(SESSION_ACTIVE, "m_visible", 1, &sha_b);
        let server = start_attachment_server(vec![expected_a.clone(), expected_b.clone()]).await;
        let (mut rt, events_tx, target) = build_chat_runtime(
            &server.backend,
            Some(SESSION_PREV),
            prehydrated_messages(&sha_a, &sha_b, &sha_off),
        );

        // Ordering B: frame 1 queues Action::Visible(true), frame 2 runs it before Event::Connected.
        // Switching from SESSION_PREV must never issue a read on the previous session's backend.
        rt.frame(0.0);
        rt.frame(1.0 / 60.0);
        rt.update_if(|s, _| poll_chat(s, 16));
        rt.frame(1.0 / 60.0);
        tokio::time::sleep(Duration::from_millis(60)).await;
        assert!(
            server.reads.lock().unwrap().is_empty(),
            "no read may fire against previous or unbound backend before Event::Connected: {:?}",
            server.reads.lock().unwrap()
        );

        events_tx.try_send(Event::Connected(target)).unwrap();
        drive_until_both_enlarge(&mut rt).await;

        let reads = server.reads.lock().unwrap().clone();
        assert_only_two_visible_reads(&reads, &expected_a, &expected_b);
    });
}

#[test]
fn pending_selection_suppresses_attachment_reads_even_when_chips_are_mounted() {
    crate::platform::block_on(async {
        let (sha_a, sha_b) = (sha('a'), sha('b'));
        let expected_a = attachment_path(SESSION_ACTIVE, "m_visible", 0, &sha_a);
        let expected_b = attachment_path(SESSION_ACTIVE, "m_visible", 1, &sha_b);
        let server = start_attachment_server(vec![expected_a, expected_b]).await;
        let mut target = server.backend.clone();
        target.session = SESSION_ACTIVE.into();

        let mut s = init();
        s.screen = Screen::Chat {
            launcher: Some(Box::new(Launcher::fixture())),
        };
        s.phase = Phase::Ready;
        s.transcript_display.pictures.bind(target);
        fixture_pending_selection(&mut s, "ses_next", "Next conversation");
        assert!(crate::launcher::pending_selection(&s).is_some());

        fn render_pending_selection_chips(s: &State, _: &mut Cx<State>) -> El {
            let src_a = PictureSource::Attachment(Reference {
                message: "m_visible".into(),
                ordinal: 0,
                sha256: sha('a'),
            });
            let src_b = PictureSource::Attachment(Reference {
                message: "m_visible".into(),
                ordinal: 1,
                sha256: sha('b'),
            });
            crate::strings::with_locale("en", || {
                rune::row()
                    .child(attachment_chip(
                        s,
                        "m_visible-file-0-image".into(),
                        "m_visible-file-0",
                        None,
                        &src_a,
                        "alpha.png",
                        "image/png",
                        None,
                    ))
                    .child(attachment_chip(
                        s,
                        "m_visible-file-1-image".into(),
                        "m_visible-file-1",
                        None,
                        &src_b,
                        "beta.png",
                        "image/png",
                        None,
                    ))
            })
        }
        let mut rt = Runtime::new(
            s,
            render_pending_selection_chips,
            (640.0, 240.0),
            Env::new(false, 1.0),
        );

        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
            rt.update_if(|s, _| poll_chat(s, 16));
        }
        tokio::time::sleep(Duration::from_millis(80)).await;

        assert!(
            has_both_mounted_chips(&rt),
            "both attachment chips must be mounted during pending_selection"
        );
        assert_eq!(
            rt.state.transcript_display.pictures.image_count(),
            0,
            "pending_selection must not register picture decode slots"
        );
        assert!(
            server.reads.lock().unwrap().is_empty(),
            "pending_selection must suppress all session-attachment reads: {:?}",
            server.reads.lock().unwrap()
        );
        assert!(
            !has_any_enlarge_button(&rt),
            "pending_selection must not mount -enlarge buttons"
        );
    });
}

async fn settle_quiet(rt: &mut Runtime<State>) {
    for _ in 0..6 {
        rt.update_if(|s, _| poll_chat(s, 16));
        rt.frame(1.0 / 60.0);
    }
    tokio::time::sleep(Duration::from_millis(60)).await;
}

fn install_connected_channel(rt: &mut Runtime<State>, target: Backend) -> Sender<Event> {
    let (tx, rx) = bounded(16);
    rt.update(|s, _| {
        s.phase = Phase::Ready;
        s.incoming = Some(rx);
    });
    tx.try_send(Event::Connected(target)).unwrap();
    tx
}

#[test]
fn terminal_ruptures_block_stale_reads_and_resume_after_real_bind() {
    crate::platform::block_on(async {
        let (sha_a, sha_b, sha_off) = (sha('a'), sha('b'), sha('c'));
        let expected_a = attachment_path(SESSION_ACTIVE, "m_visible", 0, &sha_a);
        let expected_b = attachment_path(SESSION_ACTIVE, "m_visible", 1, &sha_b);
        let server = start_attachment_server(vec![expected_a.clone(), expected_b.clone()]).await;
        let (mut rt, events_tx, target) = build_chat_runtime(
            &server.backend,
            None,
            prehydrated_messages(&sha_a, &sha_b, &sha_off),
        );

        events_tx
            .try_send(Event::Connected(target.clone()))
            .unwrap();
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        // 1. Incoming channel closed (terminal rupture via suspend_preserving_page_retry):
        // preserved history must not rearm reads against the dead session until rebound.
        server.reads.lock().unwrap().clear();
        drop(events_tx);
        settle_quiet(&mut rt).await;
        assert_eq!(rt.state.phase, Phase::Failed);
        assert!(
            server.reads.lock().unwrap().is_empty(),
            "handle_incoming_closed must not rearm reads: {:?}",
            server.reads.lock().unwrap()
        );
        let events_tx = install_connected_channel(&mut rt, target.clone());
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        // 2. WorkspaceEvent::Stopped (terminal rupture via suspend_preserving_page_retry):
        server.reads.lock().unwrap().clear();
        events_tx
            .try_send(Event::Workspace(WorkspaceEvent::Stopped {
                workspace_id: "owned".into(),
                deleted: false,
                temporary_retained: false,
            }))
            .unwrap();
        settle_quiet(&mut rt).await;
        assert_eq!(rt.state.phase, Phase::Failed);
        assert!(
            server.reads.lock().unwrap().is_empty(),
            "WorkspaceEvent::Stopped must not rearm reads: {:?}",
            server.reads.lock().unwrap()
        );
        events_tx
            .try_send(Event::Connected(target.clone()))
            .unwrap();
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        // 3. WorkspaceEvent::SessionMoved: repopulated rows before real bind must stay silent.
        server.reads.lock().unwrap().clear();
        events_tx
            .try_send(Event::Workspace(WorkspaceEvent::SessionMoved {
                workspace_id: "owned".into(),
                session_id: SESSION_ACTIVE.into(),
            }))
            .unwrap();
        rt.update_if(|s, _| poll_chat(s, 16));
        rt.update(|s, _| {
            s.messages = prehydrated_messages(&sha_a, &sha_b, &sha_off);
        });
        settle_quiet(&mut rt).await;
        assert!(
            server.reads.lock().unwrap().is_empty(),
            "SessionMoved must not issue reads before Event::Connected: {:?}",
            server.reads.lock().unwrap()
        );
        events_tx
            .try_send(Event::Connected(target.clone()))
            .unwrap();
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        // 4. Pairing loss + renew_scope must never rearm reads under the revoked scope.
        server.reads.lock().unwrap().clear();
        rt.update(|s, _| {
            crate::chat::events::connection::on_pairing_lost(s);
            s.renew_scope();
        });
        settle_quiet(&mut rt).await;
        assert!(
            server.reads.lock().unwrap().is_empty(),
            "on_pairing_lost + renew_scope must not rearm reads: {:?}",
            server.reads.lock().unwrap()
        );
        events_tx.try_send(Event::Connected(target)).unwrap();
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );
    });
}

#[test]
fn dead_cached_workspace_blocks_reads_on_return_until_rebound() {
    crate::platform::block_on(async {
        let (sha_a, sha_b, sha_off) = (sha('a'), sha('b'), sha('c'));
        let expected_a = attachment_path(SESSION_ACTIVE, "m_visible", 0, &sha_a);
        let expected_b = attachment_path(SESSION_ACTIVE, "m_visible", 1, &sha_b);
        let server = start_attachment_server(vec![expected_a.clone(), expected_b.clone()]).await;
        let (mut rt, events_tx, target) = build_chat_runtime(
            &server.backend,
            None,
            prehydrated_messages(&sha_a, &sha_b, &sha_off),
        );

        events_tx
            .try_send(Event::Connected(target.clone()))
            .unwrap();
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        // Stash the tab, disconnect its dead workspace while stashed, and return to it:
        // zero reads may fire against the dead backend until a real bind arrives.
        server.reads.lock().unwrap().clear();
        rt.update(|s, _| {
            let mut cached = crate::workspace::Cache::take(s);
            cached.disconnect_dead_workspace("owned");
            cached.apply(s);
        });
        settle_quiet(&mut rt).await;
        assert!(
            server.reads.lock().unwrap().is_empty(),
            "returning from a dead cached workspace must not issue reads: {:?}",
            server.reads.lock().unwrap()
        );
        assert!(
            !has_any_enlarge_button(&rt),
            "dead cached workspace must not keep enlarged triggers before rebind"
        );

        let _events_tx = install_connected_channel(&mut rt, target);
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );
    });
}

#[test]
fn auth_loss_and_renew_connection_unbind_same_server_caches_while_preserving_other_servers() {
    crate::platform::block_on(async {
        let (sha_a, sha_b, sha_off) = (sha('a'), sha('b'), sha('c'));
        let expected_a = attachment_path(SESSION_ACTIVE, "m_visible", 0, &sha_a);
        let expected_b = attachment_path(SESSION_ACTIVE, "m_visible", 1, &sha_b);
        let server_a =
            start_attachment_server_with_id(vec![expected_a.clone(), expected_b.clone()], "srv-a")
                .await;
        let server_b =
            start_attachment_server_with_id(vec![expected_a.clone(), expected_b.clone()], "srv-b")
                .await;
        let mut backend_a = server_a.backend.clone();
        backend_a.session = SESSION_ACTIVE.into();
        backend_a.attest_server().await.unwrap();
        let mut backend_b = server_b.backend.clone();
        backend_b.session = SESSION_ACTIVE.into();
        backend_b.attest_server().await.unwrap();

        let project_a = crate::catalog::Project {
            id: "owned".into(),
            path: "C:/fixture-a".into(),
            temporary: false,
        };
        let project_b = crate::catalog::Project {
            id: "owned".into(),
            path: "C:/fixture-b".into(),
            temporary: false,
        };

        let mut s = init();
        s.phase = Phase::Ready;
        let mut launcher = Launcher::fixture();
        launcher.connection = Some(backend_a.clone());
        launcher.project = Some(project_a.clone());
        launcher.server_id = Some("srv-a".into());
        s.screen = Screen::Chat {
            launcher: Some(Box::new(launcher)),
        };
        let mut ui = crate::workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        crate::workspace::opened(&mut s, &project_a);
        let _ = crate::workspace::bound(&mut s, &backend_a);
        s.transcript_display
            .bind(&backend_a.base, &backend_a.workspace, &backend_a.session);
        s.messages = prehydrated_messages(&sha_a, &sha_b, &sha_off);
        s.show_chat();
        let mut rt = Runtime::new(
            s,
            |s, cx| crate::strings::with_locale("en", || view(s, cx)),
            (960.0, 500.0),
            Env::new(false, 1.0),
        );

        let tx_a = install_connected_channel(&mut rt, backend_a.clone());
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_a.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        // Open tab 1 on the same server A (so tab 0 is cached) and tab 2 on distinct server B
        // (so both server A tabs are cached while server B is active).
        rt.update(|s, tx| {
            crate::workspace::new_tab(s, tx);
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(backend_a.clone());
                l.project = Some(project_a.clone());
                l.server_id = Some("srv-a".into());
            }
            crate::workspace::opened(s, &project_a);
            let _ = crate::workspace::bound(s, &backend_a);
            s.transcript_display
                .bind(&backend_a.base, &backend_a.workspace, &backend_a.session);
            s.messages = prehydrated_messages(&sha_a, &sha_b, &sha_off);
            s.show_chat();
        });
        server_a.reads.lock().unwrap().clear();
        let _tx_a1 = install_connected_channel(&mut rt, backend_a.clone());
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_a.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        rt.update(|s, tx| {
            crate::workspace::new_tab(s, tx);
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(backend_b.clone());
                l.project = Some(project_b.clone());
                l.server_id = Some("srv-b".into());
            }
            crate::workspace::opened(s, &project_b);
            let _ = crate::workspace::bound(s, &backend_b);
            s.transcript_display
                .bind(&backend_b.base, &backend_b.workspace, &backend_b.session);
            s.messages = prehydrated_messages(&sha_a, &sha_b, &sha_off);
            s.show_chat();
        });
        let _tx_b = install_connected_channel(&mut rt, backend_b.clone());
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_b.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        // Expire cached tab 0 (server A) via workspace::poll while server B is active:
        // server B must stay untouched, while both cached server A tabs (including sibling tab 1
        // hidden inside the taken workspace UI) are revoked on restore in the same turn.
        server_a.reads.lock().unwrap().clear();
        server_b.reads.lock().unwrap().clear();
        tx_a.try_send(Event::authentication_required(backend_a.clone()))
            .unwrap();
        rt.update(|s, tx| {
            assert!(crate::workspace::poll(s, 0.0, tx));
            assert!(!s.screen.launcher().unwrap().authentication_required);
        });
        settle_quiet(&mut rt).await;
        assert!(has_both_visible_enlarge_buttons(&rt));
        assert!(server_b.reads.lock().unwrap().is_empty());

        for tab in [1, 0] {
            rt.update(|s, tx| crate::workspace::select_index(s, tab, tx));
            assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), tab);
            settle_quiet(&mut rt).await;
            assert!(
                server_a.reads.lock().unwrap().is_empty(),
                "cached server A tab {tab} must not issue reads after hidden auth expiry: {:?}",
                server_a.reads.lock().unwrap()
            );
            assert!(!has_any_enlarge_button(&rt));
        }

        // Returning to cached tab 2 (server B) must preserve its live connection and reload cleanly.
        rt.update(|s, tx| crate::workspace::select_index(s, 2, tx));
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_index(), 2);
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_b.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );

        // Rebind tab 0 and tab 1 on server A, keep tab 1 active (so workspace::poll parks it via
        // Cache::park), then expire cached tab 0: the parked active tab must also be revoked.
        rt.update(|s, tx| {
            crate::workspace::select_index(s, 0, tx);
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(backend_a.clone());
                l.server_id = Some("srv-a".into());
            }
            let _ = crate::workspace::bound(s, &backend_a);
        });
        let tx_a2 = install_connected_channel(&mut rt, backend_a.clone());
        drive_until_both_enlarge(&mut rt).await;
        rt.update(|s, tx| {
            crate::workspace::select_index(s, 1, tx);
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(backend_a.clone());
                l.server_id = Some("srv-a".into());
            }
            let _ = crate::workspace::bound(s, &backend_a);
        });
        let _tx_a3 = install_connected_channel(&mut rt, backend_a.clone());
        drive_until_both_enlarge(&mut rt).await;
        server_a.reads.lock().unwrap().clear();
        tx_a2
            .try_send(Event::authentication_required(backend_a.clone()))
            .unwrap();
        rt.update(|s, tx| {
            assert!(crate::workspace::poll(s, 0.0, tx));
            if let Some(l) = s.screen.launcher_mut() {
                l.authentication_required = false;
            }
            s.show_chat();
        });
        settle_quiet(&mut rt).await;
        assert!(
            server_a.reads.lock().unwrap().is_empty(),
            "parked active tab on expired server A must not issue reads: {:?}",
            server_a.reads.lock().unwrap()
        );
        assert!(!has_any_enlarge_button(&rt));

        // Rebind tab 0 on server A, stash it again, then renew server A's connection (new Http client):
        // renew_connection sets rebind_after_send and must unbind cached old-connection reads until rebound.
        rt.update(|s, tx| {
            crate::workspace::select_index(s, 0, tx);
            let _ = crate::workspace::bound(s, &backend_a);
            s.show_chat();
        });
        let _tx_a4 = install_connected_channel(&mut rt, backend_a.clone());
        drive_until_both_enlarge(&mut rt).await;
        rt.update(|s, tx| crate::workspace::select_index(s, 2, tx));

        let mut renewed_a = Backend::unauthenticated(&server_a.backend.base).unwrap();
        renewed_a.workspace = "owned".into();
        renewed_a.session = SESSION_ACTIVE.into();
        renewed_a.attest_server().await.unwrap();
        server_a.reads.lock().unwrap().clear();
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(renewed_a.clone());
                l.server_id = Some("srv-a".into());
            }
            crate::workspace::renew_connection(s);
        });
        rt.update(|s, tx| crate::workspace::select_index(s, 0, tx));
        assert_eq!(
            rt.state
                .screen
                .launcher()
                .and_then(|l| l.rebind_after_send.as_deref()),
            Some(SESSION_ACTIVE),
            "renew_connection must defer rebind on cached tab with an active session"
        );
        settle_quiet(&mut rt).await;
        assert!(
            server_a.reads.lock().unwrap().is_empty(),
            "renewed cached tab waiting on rebind_after_send must not read via old connection: {:?}",
            server_a.reads.lock().unwrap()
        );

        rt.update(|s, _| {
            let _ = crate::workspace::bound(s, &renewed_a);
        });
        let _tx_renewed = install_connected_channel(&mut rt, renewed_a);
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_a.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );
    });
}

#[test]
fn catalogue_stopped_unbinds_active_tab_only_for_exact_workspace_and_connection() {
    crate::platform::block_on(async {
        let (sha_a, sha_b, sha_off) = (sha('a'), sha('b'), sha('c'));
        let expected_a = attachment_path(SESSION_ACTIVE, "m_visible", 0, &sha_a);
        let expected_b = attachment_path(SESSION_ACTIVE, "m_visible", 1, &sha_b);
        let server_a =
            start_attachment_server_with_id(vec![expected_a.clone(), expected_b.clone()], "srv-a")
                .await;
        let server_b =
            start_attachment_server_with_id(vec![expected_a.clone(), expected_b.clone()], "srv-b")
                .await;
        let (mut rt, events_tx, target) = build_chat_runtime(
            &server_a.backend,
            None,
            prehydrated_messages(&sha_a, &sha_b, &sha_off),
        );
        rt.update(|s, _| {
            let mut launcher = Launcher::fixture();
            launcher.connection = Some(target.clone());
            s.screen = Screen::Chat {
                launcher: Some(Box::new(launcher)),
            };
        });

        events_tx
            .try_send(Event::Connected(target.clone()))
            .unwrap();
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_a.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );
        server_a.reads.lock().unwrap().clear();

        // Different workspace on the same server must not disturb active workspace media.
        rt.update(|s, _| {
            assert!(!crate::workspace::deliver_detached_events(
                s,
                &[WorkspaceEvent::Stopped {
                    workspace_id: "other-workspace".into(),
                    deleted: false,
                    temporary_retained: false,
                }],
            ));
        });
        settle_quiet(&mut rt).await;
        assert!(has_both_visible_enlarge_buttons(&rt));
        assert!(server_a.reads.lock().unwrap().is_empty());

        // Same workspace ID on a different server connection must not disturb server A's media.
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(server_b.backend.clone());
            }
            assert!(!crate::workspace::deliver_detached_events(
                s,
                &[WorkspaceEvent::Stopped {
                    workspace_id: "owned".into(),
                    deleted: false,
                    temporary_retained: false,
                }],
            ));
        });
        settle_quiet(&mut rt).await;
        assert!(has_both_visible_enlarge_buttons(&rt));
        assert!(server_a.reads.lock().unwrap().is_empty());

        // Exact workspace + connection Stopped via catalogue must unbind active tab immediately.
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.connection = Some(target.clone());
            }
            assert!(crate::workspace::deliver_detached_events(
                s,
                &[WorkspaceEvent::Stopped {
                    workspace_id: "owned".into(),
                    deleted: false,
                    temporary_retained: false,
                }],
            ));
        });
        settle_quiet(&mut rt).await;
        assert!(
            server_a.reads.lock().unwrap().is_empty(),
            "catalogue Stopped on active workspace must not rearm reads: {:?}",
            server_a.reads.lock().unwrap()
        );
        assert!(!has_any_enlarge_button(&rt));

        events_tx.try_send(Event::Connected(target)).unwrap();
        drive_until_both_enlarge(&mut rt).await;
        assert_only_two_visible_reads(
            &server_a.reads.lock().unwrap().clone(),
            &expected_a,
            &expected_b,
        );
    });
}
