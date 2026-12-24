//! Deterministic occurrence-authority tests for cold session selection, A-after-B,
//! A->B->A, draft/reading survival, and initial-reader suspension across bind_restored.

use super::{
    Backend, Instant, Project, Reply, Session, bounded,
    selection::{PendingSelection, SelectionAdmit},
};
use crate::{Phase, State};
use rune::{Env, Runtime, edit::TextEdit};
use serde_json::json;

fn attested_backend() -> (Backend, codenomad_client::Receiver<()>) {
    fixture_backend("c01-occurrence", |_| None)
}

/// An attested server with an open event stream. `answer` replies to any other path; a path it
/// leaves to `None` stays unanswered.
pub(super) fn fixture_backend(
    server_id: &'static str,
    answer: impl Fn(&str) -> Option<(u16, serde_json::Value)> + Send + Sync + 'static,
) -> (Backend, codenomad_client::Receiver<()>) {
    let answer = std::sync::Arc::new(answer);
    crate::platform::block_on(async {
        use crate::files::test_http::Http;
        let http = Http::new().await;
        let backend = http.backend.clone();
        let (hold, live) = bounded::<()>(1);
        crate::platform::spawn(async move {
            while let Some(socket) =
                codenomad_client::runtime::until_closed(&hold, http.accept_socket()).await
            {
                let (hold, answer) = (hold.clone(), answer.clone());
                crate::platform::spawn(async move {
                    let Some(mut req) = Http::read_until_closed(socket, &hold).await else {
                        return;
                    };
                    let path = req
                        .header
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .and_then(|raw| raw.split('?').next())
                        .unwrap_or("");
                    if path == "/api/meta" {
                        let _ = req
                            .try_reply(
                                200,
                                json!({
                                    "apiContract": 1,
                                    "serverId": server_id,
                                    "capabilities": ["history-prefetch"],
                                }),
                            )
                            .await;
                    } else if path == "/api/events" {
                        req.send_open(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                            b"data: {\"type\":\"instance.eventStatus\",\"instanceId\":\"owned\",\"status\":\"connected\"}\n\n",
                        )
                        .await;
                        codenomad_client::runtime::until_closed(
                            &hold,
                            std::future::pending::<()>(),
                        )
                        .await;
                    } else if let Some((status, body)) = answer(path) {
                        let _ = req.try_reply(status, body).await;
                    } else {
                        codenomad_client::runtime::until_closed(
                            &hold,
                            std::future::pending::<()>(),
                        )
                        .await;
                    }
                });
            }
        });
        backend.attest_server().await.unwrap();
        (backend, live)
    })
}

pub(super) fn session_backend(base: &Backend, id: &str) -> Backend {
    Backend {
        workspace: "owned".into(),
        session: id.into(),
        client_id: format!("client-{id}"),
        session_directory: Some("/private".into()),
        ..base.clone()
    }
}

fn sample_rows(prefix: &str, count: usize) -> Vec<crate::history::Row> {
    (0..count)
        .map(|i| {
            let id = format!("{prefix}-{i:02}");
            let value = if i % 2 == 0 {
                json!({
                    "id": id,
                    "type": "user",
                    "time": { "created": 1_700_000_000_000u64 + (i as u64) * 1000 },
                    "text": format!(
                        "{prefix} user turn {i:02} with enough prose to occupy multiple lines in the transcript viewport."
                    ),
                })
            } else {
                json!({
                    "id": id,
                    "type": "assistant",
                    "agent": "build",
                    "model": { "providerID": "fixture", "id": "fixture" },
                    "time": {
                        "created": 1_700_000_000_000u64 + (i as u64) * 1000,
                        "completed": 1_700_000_000_500u64 + (i as u64) * 1000
                    },
                    "content": [{
                        "type": "text",
                        "text": format!(
                            "{prefix} assistant reply {i:02} describing details cleanly across the visible reading area."
                        )
                    }],
                })
            };
            crate::history::decode_message(&value).unwrap().into()
        })
        .collect()
}

pub(super) fn workspace_runtime(backend: &Backend, listed: &[&str]) -> Runtime<State> {
    let project = Project {
        id: "owned".into(),
        path: "/private".into(),
        temporary: false,
    };
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    crate::settings::fixture_transcript(&mut s, json!({}));
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    crate::workspace::opened(&mut s, &project);
    if let Some(l) = s.screen.launcher_mut() {
        l.connection = Some(backend.clone());
        l.project = Some(project.clone());
        l.sessions = listed
            .iter()
            .map(|id| Session {
                id: (*id).into(),
                title: format!("Title {id}"),
            })
            .collect();
        l.listed_sessions = listed.iter().map(|id| (*id).into()).collect();
    }
    Runtime::new(s, crate::view, (1400.0, 900.0), Env::new(false, 1.0))
}

#[test]
fn selection_decision_rejects_stale_occurrence_even_for_same_session_id() {
    let pending = PendingSelection {
        occurrence: 2,
        ticket: 7,
        connection_generation: 3,
        cold: None,
        close_mission_reader: false,
        mission_navigation: None,
        rebinding_failed: false,
        target: String::new(),
        answer: None,
    };
    assert_eq!(pending.decide(2, 7, 3), SelectionAdmit::Current);
    assert_eq!(pending.decide(2, 7, 4), SelectionAdmit::StaleConnection);
    // Occurrence 1 arriving after A -> B -> A (occurrence 2) is rejected even if the ticket matches.
    assert_eq!(pending.decide(1, 7, 3), SelectionAdmit::Superseded);
    assert_eq!(pending.decide(2, 8, 3), SelectionAdmit::Superseded);
    assert!(pending.is_visible(7, 3, false));
    assert!(!pending.is_visible(8, 3, false));
    assert!(!pending.is_visible(7, 4, false));
    assert!(!pending.is_visible(7, 3, true));
}

#[test]
fn non_cold_selection_of_a_is_superseded_by_b_and_late_a_cannot_publish() {
    let (base, _hold) = attested_backend();
    // Omit ses-a from listed sessions so choosing ses-a takes the non-cold path (known == None).
    let mut rt = workspace_runtime(&base, &["ses-init", "ses-b"]);
    let b_init = session_backend(&base, "ses-init");
    let b_a = session_backend(&base, "ses-a");
    let b_b = session_backend(&base, "ses-b");

    rt.update(|s, tx| super::bind_for_test(s, b_init.clone(), "Init".into(), None, "root", tx));
    rt.state.phase = Phase::Ready;
    rt.state.draft = TextEdit::new("init draft");

    // 1. Start non-cold selection for A (not in listed sessions).
    rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
    let occ_a = {
        let l = rt.state.screen.launcher().unwrap();
        assert!(l.pending);
        assert!(l.has_pending_selection());
        assert!(!l.has_cold_selection());
        assert!(
            l.can_select_session(),
            "non-cold in-flight selection must stay superseding-capable"
        );
        l.pending_selection.as_ref().unwrap().occurrence
    };

    // 2. User chooses B before A finishes; B must supersede A cleanly.
    rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
    let occ_b = {
        let l = rt.state.screen.launcher().unwrap();
        assert!(l.has_pending_selection());
        assert_eq!(
            super::pending_selection(&rt.state).map(|(id, _)| id),
            Some("ses-b")
        );
        let occ_b = l.pending_selection.as_ref().unwrap().occurrence;
        assert_ne!(occ_b, occ_a);
        occ_b
    };

    // 3. A late Reply::Selected from A (occ_a) must be rejected and must not overwrite B or draft.
    let (late_a_out, late_a_in) = bounded(1);
    rt.state.screen.launcher_mut().unwrap().result = Some(late_a_in);
    late_a_out
        .try_send(Ok(Reply::Selected(
            occ_a,
            vec![],
            Some((
                b_a.clone(),
                "Session A".into(),
                None,
                Instant::now(),
                "root".into(),
            )),
            None,
        )))
        .unwrap();
    rt.update(|s, tx| assert!(super::poll(s, tx)));
    assert_eq!(
        crate::workspace::active_session(&rt.state),
        Some("ses-init")
    );
    assert_eq!(rt.state.draft.text, "init draft");

    // 4. Now choose B cleanly and deliver B's valid occurrence; then verify late A cannot overwrite B.
    rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
    let (b_out, b_in) = bounded(1);
    let occ_b2 = rt
        .state
        .screen
        .launcher_mut()
        .unwrap()
        .replace_selection_result(b_in);
    assert!(occ_b2 > occ_b);
    b_out
        .try_send(Ok(Reply::Selected(
            occ_b2,
            vec![],
            Some((b_b, "Session B".into(), None, Instant::now(), "root".into())),
            None,
        )))
        .unwrap();
    rt.update(|s, tx| assert!(super::poll(s, tx)));
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
    assert_eq!(rt.state.chat_title, "Session B");
    rt.state.draft = TextEdit::new("draft B");

    // A stray Reply::Selected for A arriving after B settled has no matching pending selection.
    let (stray_out, stray_in) = bounded(1);
    {
        let l = rt.state.screen.launcher_mut().unwrap();
        l.result = Some(stray_in);
        l.pending = true;
    }
    stray_out
        .try_send(Ok(Reply::Selected(
            occ_a,
            vec![],
            Some((b_a, "Stale A".into(), None, Instant::now(), "root".into())),
            None,
        )))
        .unwrap();
    rt.update(|s, tx| assert!(super::poll(s, tx)));
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
    assert_eq!(rt.state.chat_title, "Session B");
    assert_eq!(rt.state.draft.text, "draft B");
}

#[test]
fn a_then_b_then_a_rejects_occurrence_one_and_preserves_draft_and_reading() {
    let (base, _hold) = attested_backend();
    let mut rt = workspace_runtime(&base, &["ses-a", "ses-b"]);
    let b_a = session_backend(&base, "ses-a");
    let b_b = session_backend(&base, "ses-b");

    // 1. Open A (occurrence 1) with scrollable history, scroll up to a mid-history passage, and write a draft.
    rt.update(|s, tx| super::bind_for_test(s, b_a.clone(), "Session A".into(), None, "root", tx));
    let (mut reader_a1, lane_a1) = crate::chat::reader::Reader::fixture_open();
    reader_a1.install(false);
    let stamp_a = "a".repeat(64);
    let scope_a = crate::chat::session_cache::Scope::new(&b_a, "/private", &stamp_a).unwrap();
    reader_a1.snapshot_scope = Some(Box::new((scope_a, b_a.history_fence())));
    rt.state.incoming = None;
    rt.state.commands = None;
    rt.state.reader = Some(reader_a1);
    rt.state.messages = sample_rows("msg-a", 24);
    rt.state
        .transcript_display
        .messages
        .admit_window(&rt.state.messages);
    rt.state.phase = Phase::Ready;
    rt.state.draft = TextEdit::new("draft A");
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    for _ in 0..8 {
        rt.wheel(700.0, 420.0, 180.0);
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));
    let bounds = rt.state.tool_diff_preferences.history_bounds.get();
    let saved_a_bookmark = rt
        .state
        .reader
        .as_ref()
        .unwrap()
        .bookmark_at(rt.state.transcript_display.reading(), bounds);
    assert!(matches!(
        saved_a_bookmark,
        crate::chat::reading::Bookmark::Message { .. }
    ));

    // 2. Start occurrence 1 selection bookkeeping, then switch A -> B.
    let occ_a1 = rt
        .state
        .screen
        .launcher_mut()
        .unwrap()
        .next_selection_occurrence();
    rt.update(|s, tx| super::bind_for_test(s, b_b.clone(), "Session B".into(), None, "root", tx));
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-b"));
    assert!(
        lane_a1.events.is_closed(),
        "binding B must drop A(occ 1)'s ReadingLane so A(occ 1) recovery cannot publish later"
    );
    rt.state.phase = Phase::Ready;
    rt.state.messages = sample_rows("msg-b", 6);
    rt.state.draft = TextEdit::new("draft B");

    // 3. Switch B -> A (occurrence 2). Verify warm preview preserves A's bookmark and rejects occ_a1.
    rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
    assert_eq!(
        super::pending_warm_preview(&rt.state).map(|(snap, _)| snap.bookmark.clone()),
        Some(saved_a_bookmark.clone()),
        "A -> B -> A must retain A's saved mid-history bookmark"
    );
    let occ_a2 = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .pending_selection
        .as_ref()
        .unwrap()
        .occurrence;
    assert_ne!(occ_a2, occ_a1);

    // Late Reply::Selected for A(occ 1) has the exact same session ID ("ses-a") but stale occurrence.
    let (late_a1_out, late_a1_in) = bounded(1);
    rt.state.screen.launcher_mut().unwrap().result = Some(late_a1_in);
    late_a1_out
        .try_send(Ok(Reply::Selected(
            occ_a1,
            vec![],
            Some((
                b_a.clone(),
                "Stale A1".into(),
                None,
                Instant::now(),
                "root".into(),
            )),
            None,
        )))
        .unwrap();
    rt.update(|s, tx| assert!(super::poll(s, tx)));
    assert_eq!(
        crate::workspace::active_session(&rt.state),
        Some("ses-b"),
        "A(occ 1) must never bind over B when occurrence 2 was expected"
    );
    assert_eq!(rt.state.draft.text, "draft B");

    // 4. Complete A(occ 2) cleanly and prove A's draft and mid-history bookmark survive.
    rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
    let (a2_out, a2_in) = bounded(1);
    let occ_a2_live = rt
        .state
        .screen
        .launcher_mut()
        .unwrap()
        .replace_selection_result_with_stamp(a2_in, stamp_a);
    a2_out
        .try_send(Ok(Reply::Selected(
            occ_a2_live,
            vec![],
            Some((b_a, "Session A".into(), None, Instant::now(), "root".into())),
            None,
        )))
        .unwrap();
    rt.update(|s, tx| assert!(super::poll(s, tx)));
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
    assert_eq!(rt.state.draft.text, "draft A");
    assert_eq!(
        rt.state.reader.as_ref().unwrap().bookmark(),
        &saved_a_bookmark,
        "A(occ 2) must restore A's reading bookmark"
    );
}

#[test]
fn returning_to_active_session_cancels_in_flight_switch_across_entry_points_and_restores_reading() {
    let (base, _hold) = attested_backend();
    let mut rt = workspace_runtime(&base, &["ses-a", "ses-b"]);
    let b_a = session_backend(&base, "ses-a");
    let b_b = session_backend(&base, "ses-b");

    // Warm ses-b at Bookmark::Latest so Frame-0 preview scrolls "history" to bottom.
    rt.update(|s, tx| super::bind_for_test(s, b_b.clone(), "Session B".into(), None, "root", tx));
    let (mut reader_b, _lane_b) = crate::chat::reader::Reader::fixture_open();
    reader_b.install(false);
    let stamp_b = "b".repeat(64);
    let scope_b = crate::chat::session_cache::Scope::new(&b_b, "/private", &stamp_b).unwrap();
    reader_b.snapshot_scope = Some(Box::new((scope_b, b_b.history_fence())));
    rt.state.incoming = None;
    rt.state.commands = None;
    rt.state.reader = Some(reader_b);
    rt.state.messages = sample_rows("msg-b", 24);
    rt.state
        .transcript_display
        .messages
        .admit_window(&rt.state.messages);
    rt.state.phase = Phase::Ready;
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }

    // Move to ses-a, scroll away from bottom, and type a draft.
    rt.update(|s, tx| super::bind_for_test(s, b_a.clone(), "Session A".into(), None, "root", tx));
    let (mut reader_a, _lane_a) = crate::chat::reader::Reader::fixture_open();
    reader_a.install(false);
    rt.state.incoming = None;
    rt.state.commands = None;
    rt.state.reader = Some(reader_a);
    rt.state.messages = sample_rows("msg-a", 24);
    rt.state
        .transcript_display
        .messages
        .admit_window(&rt.state.messages);
    rt.state.phase = Phase::Ready;
    rt.state.draft = TextEdit::new("keep draft A");
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    for _ in 0..8 {
        rt.wheel(700.0, 420.0, 180.0);
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.scroll_at_bottom("history"), Some(false));

    // Exercise all three return-to-active entry points: choose_child_ticket, choose_mission_conversation, choose.
    for mode in 0..3 {
        rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
        assert!(super::selection_pending(&rt.state));
        assert!(super::pending_warm_preview(&rt.state).is_some());
        rt.frame(1.0 / 60.0);

        rt.update(|s, tx| match mode {
            0 => super::choose_child_ticket(s, "ses-a".into(), None, tx),
            1 => super::choose_mission_conversation(s, "ses-a".into(), Some((1, 1)), None, tx),
            _ => super::choose(s, "ses-a".into(), tx),
        });
        assert!(
            !super::selection_pending(&rt.state),
            "returning to active session (mode {mode}) must cancel in-flight selection immediately"
        );
        assert!(super::pending_selection(&rt.state).is_none());
        for _ in 0..2 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
        assert_eq!(rt.state.draft.text, "keep draft A");
        assert_eq!(
            rt.scroll_at_bottom("history"),
            Some(false),
            "A's mid-history reading position must be restored after cancelling warm B preview (mode {mode})"
        );
    }
}

#[test]
fn bind_restored_initial_reader_suspends_on_selection_and_cannot_publish_during_pending_b() {
    let (base, _hold) = attested_backend();
    let mut rt = workspace_runtime(&base, &["ses-a", "ses-b"]);
    let b_a = session_backend(&base, "ses-a");
    let proof = Some((b_a.history_fence(), "a".repeat(64)));

    // bind_restored creates an un-installed reader (cold_initial == false, installed == false).
    rt.update(|s, tx| {
        super::bind_restored_for_test(s, b_a.clone(), "Restored A".into(), "root", proof, tx);
    });
    let (reader_a, lane_a) = crate::chat::reader::Reader::fixture_open();
    let initial_gen = lane_a.demand.current().generation;
    rt.state.incoming = None;
    rt.state.commands = None;
    rt.state.reader = Some(reader_a);
    rt.state.messages.clear();

    // Choosing B must suspend A's un-installed restored reader and hide conversation_shown.
    rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
    assert_eq!(
        super::pending_selection(&rt.state).map(|(id, _)| id),
        Some("ses-b")
    );
    assert!(
        !crate::timeline::conversation_shown(&rt.state),
        "conversation_shown must be false while pending_selection_view owns history"
    );
    assert!(
        rt.state.reader.as_ref().unwrap().is_hidden(),
        "bind_restored un-installed reader must suspend on switch to B"
    );
    let suspended = lane_a.demand.current();
    assert!(suspended.generation > initial_gen);
    assert!(suspended.target.is_none());

    // A late ReaderSync from A on the old generation must never publish while B is pending.
    let stale_page = crate::history::Page {
        rows: sample_rows("late-a", 2),
        older: None,
        newer: None,
        running: false,
        user_file_references: true,
    };
    lane_a
        .events
        .try_send((
            initial_gen,
            0,
            crate::transport::Event::ReaderSync {
                page: stale_page,
                version: 1,
            },
        ))
        .unwrap();
    rt.update(|s, _| {
        crate::chat::events::poll_chat(s, 64);
    });
    assert!(
        rt.state.messages.is_empty(),
        "late A ReaderSync must not publish while B selection is pending"
    );

    // Cancelling B back to A must wake and resume A's suspended restored reader cleanly.
    let wakes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let wake_counter = wakes.clone();
    rt.state.wake = std::sync::Arc::new(move || {
        wake_counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    });
    rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
    assert!(
        wakes.load(std::sync::atomic::Ordering::SeqCst) > 0,
        "cancelling pending selection back to active must trigger an explicit wake"
    );
    assert!(crate::timeline::conversation_shown(&rt.state));
    rt.update(|s, _| {
        crate::chat::events::poll_chat(s, 64);
    });
    assert!(!rt.state.reader.as_ref().unwrap().is_hidden());
    assert!(lane_a.demand.current().target.is_some());
}

#[test]
fn stale_explicit_ticket_cannot_cancel_or_override_newer_pending_selection() {
    let (base, _hold) = attested_backend();
    let mut rt = workspace_runtime(&base, &["ses-a", "ses-b", "ses-c"]);
    let b_a = session_backend(&base, "ses-a");
    rt.update(|s, tx| super::bind_for_test(s, b_a, "Session A".into(), None, "root", tx));
    rt.state.phase = Phase::Ready;

    rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
    let stale_ticket = rt.state.notifications.navigation_ticket();

    rt.update(|s, tx| super::choose(s, "ses-c".into(), tx));
    assert_eq!(
        super::pending_selection(&rt.state).map(|(id, _)| id),
        Some("ses-c")
    );

    // Stale ticket calls must be ignored without cancelling ses-c.
    rt.update(|s, tx| super::choose_destination(s, "ses-a".into(), Some(stale_ticket), tx));
    rt.update(|s, tx| super::choose_child_ticket(s, "ses-a".into(), Some(stale_ticket), tx));
    rt.update(|s, tx| super::choose_destination(s, "ses-b".into(), Some(stale_ticket), tx));
    assert_eq!(
        super::pending_selection(&rt.state).map(|(id, _)| id),
        Some("ses-c")
    );
}

#[test]
fn reconnecting_failed_session_cannot_be_cancelled_by_reselecting_active_session() {
    let (base, _hold) = attested_backend();
    let mut rt = workspace_runtime(&base, &["ses-a", "ses-b"]);
    let b_a = session_backend(&base, "ses-a");
    rt.update(|s, tx| super::bind_for_test(s, b_a.clone(), "Session A".into(), None, "root", tx));
    rt.state.draft = TextEdit::new("keep failed draft A");
    rt.state.phase = Phase::Failed;
    rt.state.commands = None;
    rt.state.incoming = None;

    rt.update(crate::retry_connection);
    assert!(rt.state.phase == Phase::Reconnecting);
    let (rebind_occ, rebind_ticket) = {
        let l = rt.state.screen.launcher().unwrap();
        assert!(l.pending);
        assert!(l.is_rebinding_failed());
        (
            l.pending_selection.as_ref().unwrap().occurrence,
            rt.state.notifications.navigation_ticket(),
        )
    };

    // Re-selecting the active session (or invoking retry again) must leave reconnection intact.
    rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
    rt.update(|s, tx| super::choose_destination(s, "ses-a".into(), None, tx));
    rt.update(|s, tx| super::choose_child_ticket(s, "ses-a".into(), None, tx));
    rt.update(|s, tx| {
        super::choose_mission_conversation(s, "ses-a".into(), Some((1, 1)), None, tx)
    });
    rt.update(crate::retry_connection);

    assert!(rt.state.phase == Phase::Reconnecting);
    assert_eq!(rt.state.notifications.navigation_ticket(), rebind_ticket);
    {
        let l = rt.state.screen.launcher().unwrap();
        assert!(l.pending);
        assert!(l.is_rebinding_failed());
        assert_eq!(l.pending_selection.as_ref().unwrap().occurrence, rebind_occ);
    }

    // Reconnection still settles cleanly without deadlocking.
    rt.state
        .screen
        .launcher_mut()
        .unwrap()
        .send_selected_for_test(b_a, "Session A");
    rt.update(|s, tx| assert!(super::poll(s, tx)));
    assert!(rt.state.phase == Phase::Reconnecting);
    assert!(rt.state.commands.is_some());
    assert!(rt.state.incoming.is_some());
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
    assert_eq!(rt.state.draft.text, "keep failed draft A");
}

#[test]
fn switching_away_from_reconnecting_failed_session_restores_failed_phase_without_deadlock() {
    let (base, _hold) = attested_backend();
    let mut rt = workspace_runtime(&base, &["ses-a", "ses-b"]);
    let b_a = session_backend(&base, "ses-a");
    let b_b = session_backend(&base, "ses-b");
    rt.update(|s, tx| super::bind_for_test(s, b_a.clone(), "Session A".into(), None, "root", tx));
    rt.state.draft = TextEdit::new("draft A");
    rt.state.phase = Phase::Failed;
    rt.state.commands = None;
    rt.state.incoming = None;

    // 1. Start reconnecting A, then switch to B; B failing must leave A in Phase::Failed (Retry usable).
    rt.update(crate::retry_connection);
    assert!(rt.state.phase == Phase::Reconnecting);
    rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
    assert!(
        rt.state.phase == Phase::Failed,
        "superseding a failed-session rebind must restore Phase::Failed immediately"
    );
    assert!(!rt.state.screen.launcher().unwrap().is_rebinding_failed());
    assert_eq!(
        super::pending_selection(&rt.state).map(|(id, _)| id),
        Some("ses-b")
    );

    let (err_out, err_in) = bounded(1);
    rt.state.screen.launcher_mut().unwrap().result = Some(err_in);
    err_out
        .try_send(Err("sessionList.reload.error".into()))
        .unwrap();
    rt.update(|s, tx| assert!(super::poll(s, tx)));
    assert!(!rt.state.screen.launcher().unwrap().pending);
    assert!(rt.state.phase == Phase::Failed);
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
    assert_eq!(rt.state.draft.text, "draft A");

    // 2. Retry A again, switch to B, then supersede B: must still leave A in Phase::Failed.
    rt.update(crate::retry_connection);
    assert!(rt.state.phase == Phase::Reconnecting);
    rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
    assert!(rt.state.phase == Phase::Failed);
    let (b_out, b_in) = bounded(1);
    let occ_b = rt
        .state
        .screen
        .launcher_mut()
        .unwrap()
        .replace_selection_result(b_in);
    rt.state.notifications.supersede_navigation();
    b_out
        .try_send(Ok(Reply::Selected(
            occ_b,
            vec![],
            Some((b_b, "Session B".into(), None, Instant::now(), "root".into())),
            None,
        )))
        .unwrap();
    rt.update(|s, tx| assert!(super::poll(s, tx)));
    assert!(!rt.state.screen.launcher().unwrap().pending);
    assert!(rt.state.phase == Phase::Failed);
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
    assert_eq!(rt.state.draft.text, "draft A");

    // 3. Retry A, switch to B, then click back on A: must start a fresh reconnection of A cleanly.
    rt.update(crate::retry_connection);
    assert!(rt.state.phase == Phase::Reconnecting);
    rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
    assert!(rt.state.phase == Phase::Failed);
    rt.update(|s, tx| super::choose(s, "ses-a".into(), tx));
    assert!(rt.state.phase == Phase::Reconnecting);
    assert!(rt.state.screen.launcher().unwrap().pending);
    assert!(rt.state.screen.launcher().unwrap().is_rebinding_failed());
    assert!(super::pending_selection(&rt.state).is_none());

    rt.state
        .screen
        .launcher_mut()
        .unwrap()
        .send_selected_for_test(b_a, "Session A");
    rt.update(|s, tx| assert!(super::poll(s, tx)));
    assert!(rt.state.phase == Phase::Reconnecting);
    assert!(rt.state.commands.is_some());
    assert!(rt.state.incoming.is_some());
    assert_eq!(crate::workspace::active_session(&rt.state), Some("ses-a"));
    assert_eq!(rt.state.draft.text, "draft A");
}
