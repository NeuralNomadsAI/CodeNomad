//! A chosen conversation OpenCode does not answer for in time stays the chosen one.

use super::{
    Backend,
    cold_selection_occurrence_tests::{fixture_backend, session_backend, workspace_runtime},
};
use crate::{Phase, State, files::test_http};
use rune::Runtime;
use serde_json::json;
use std::{
    sync::{
        Arc,
        atomic::{AtomicU16, Ordering::SeqCst},
    },
    time::Duration,
};

/// `ses-slow` is answered with `status`; every other conversation at once.
fn server(status: Arc<AtomicU16>) -> (Backend, codenomad_client::Receiver<()>) {
    fixture_backend("unanswered", move |path| {
        let (_, id) = path.rsplit_once("/instance/api/session/")?;
        if id.contains('/') {
            return None;
        }
        let status = if id == "ses-slow" {
            status.load(SeqCst)
        } else {
            200
        };
        let body = match status {
            200 => json!({"data":{"id":id,"title":format!("Title {id}"),
                "location":{"directory":"/private"},"time":{"created":1}}}),
            404 => json!({"_tag":"SessionNotFoundError","sessionID":id}),
            _ => json!({"error":"Workspace instance proxy failed"}),
        };
        Some((status, body))
    })
}

/// `ses-init` is on screen. The receiver hears each finished read.
fn runtime(backend: &Backend, listed: &[&str]) -> (Runtime<State>, std::sync::mpsc::Receiver<()>) {
    let mut rt = workspace_runtime(backend, listed);
    let (wake, woken) = test_http::wake_channel();
    rt.state.screen.launcher_mut().unwrap().wake = wake;
    let init = session_backend(backend, "ses-init");
    rt.update(|s, tx| super::bind_for_test(s, init, "Init".into(), None, "root", tx));
    rt.state.phase = Phase::Ready;
    (rt, woken)
}

fn until(
    rt: &mut Runtime<State>,
    woken: &std::sync::mpsc::Receiver<()>,
    done: impl Fn(&State) -> bool,
) {
    test_http::wait_woken(woken, Duration::from_secs(30), "the selection", || {
        rt.update(|s, tx| {
            super::poll(s, tx);
        });
        done(&rt.state)
    });
}

fn job_done(s: &State) -> bool {
    !s.screen.launcher().unwrap().pending
}

fn shown(s: &State) -> Option<&str> {
    crate::workspace::active_session(s)
}

fn assert_awaited(rt: &Runtime<State>, title: &str) {
    let l = rt.state.screen.launcher().unwrap();
    assert_eq!(
        super::pending_selection(&rt.state),
        Some(("ses-slow", title))
    );
    assert_eq!(l.error, None);
    assert!(l.can_select_session());
    assert!(
        l.blocks_prompt(),
        "nothing is sent to the conversation left"
    );
}

#[test]
fn an_unanswered_conversation_stays_chosen_and_opens_once_answered() {
    for (listed, title) in [
        (&["ses-init", "ses-slow"][..], "Title ses-slow"),
        // Never shown: it is opening under its own name all the same.
        (&["ses-init"][..], ""),
    ] {
        let status = Arc::new(AtomicU16::new(502));
        let (backend, _live) = server(status.clone());
        let (mut rt, woken) = runtime(&backend, listed);
        rt.update(|s, tx| super::choose(s, "ses-slow".into(), tx));
        until(&mut rt, &woken, job_done);
        assert_awaited(&rt, title);

        status.store(200, SeqCst);
        until(&mut rt, &woken, |s| shown(s) == Some("ses-slow"));
        assert_eq!(rt.state.chat_title, "Title ses-slow");
        assert_eq!(super::pending_selection(&rt.state), None);
    }
}

#[test]
fn another_choice_ends_the_wait() {
    let status = Arc::new(AtomicU16::new(502));
    let (backend, _live) = server(status.clone());
    let (mut rt, woken) = runtime(&backend, &["ses-init", "ses-slow", "ses-b"]);
    rt.update(|s, tx| super::choose(s, "ses-slow".into(), tx));
    until(&mut rt, &woken, job_done);
    assert_awaited(&rt, "Title ses-slow");

    rt.update(|s, tx| super::choose(s, "ses-b".into(), tx));
    status.store(200, SeqCst);
    until(&mut rt, &woken, |s| shown(s) == Some("ses-b"));
    assert!(!rt.state.screen.launcher().unwrap().has_pending_selection());
}

#[test]
fn a_conversation_gone_while_awaited_is_dropped_as_usual() {
    let status = Arc::new(AtomicU16::new(502));
    let (backend, _live) = server(status.clone());
    let (mut rt, woken) = runtime(&backend, &["ses-init", "ses-slow"]);
    rt.update(|s, tx| super::choose(s, "ses-slow".into(), tx));
    until(&mut rt, &woken, job_done);
    assert_awaited(&rt, "Title ses-slow");

    status.store(404, SeqCst);
    until(&mut rt, &woken, |s| {
        s.screen.launcher().unwrap().error == Some("sessionList.reload.error")
    });
    let l = rt.state.screen.launcher().unwrap();
    assert!(!l.has_pending_selection());
    assert!(l.sessions.iter().all(|row| row.id != "ses-slow"));
    assert_eq!(shown(&rt.state), Some("ses-init"));
}
