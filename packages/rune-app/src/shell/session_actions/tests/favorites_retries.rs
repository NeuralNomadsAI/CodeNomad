use super::super::{
    FAVORITES_MAX_RETRY_ATTEMPTS, favorites_retry_delay, is_favorite, poll, toggle_favorites_only,
};
use super::chat_runtime_with_sidebar;
use codenomad_client::session_actions::{FavoritesReadError, SessionFavoritesSnapshot};
use std::{collections::HashSet, net::TcpListener, time::Duration};

#[test]
fn transient_favorites_read_failure_backs_off_caps_and_resets() {
    assert_eq!(favorites_retry_delay(0), Duration::from_secs(2));
    assert_eq!(favorites_retry_delay(1), Duration::from_secs(4));
    assert_eq!(favorites_retry_delay(2), Duration::from_secs(8));
    assert_eq!(favorites_retry_delay(3), Duration::from_secs(16));

    // Bind an unaccepted local listener so spawned retry reads remain deterministically in flight
    // across multi-step `rt.frame(...)` advances instead of racing immediate Linux `ECONNREFUSED`.
    let pending_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let pending_base = format!("http://{}/", pending_listener.local_addr().unwrap());
    let mut rt = chat_runtime_with_sidebar(&pending_base);
    let backend = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();
    rt.update(|s, _| {
        s.session_actions.scope_key = Some((backend.base.clone(), project.id.clone(), 0));
        s.session_actions.favorites_attempted = true;
    });
    rt.poll = Some(|s, _, tx| poll(s, tx));

    // Failures 1..=FAVORITES_MAX_RETRY_ATTEMPTS schedule backoff via tx.wake_after and retry when due.
    for attempt in 1..=FAVORITES_MAX_RETRY_ATTEMPTS {
        let expected_secs = favorites_retry_delay(attempt - 1).as_secs_f64();
        let (done_tx, done_rx) = codenomad_client::bounded(1);
        let _ = done_tx.try_send(Err(FavoritesReadError::Transient));
        rt.update(|s, _| {
            s.session_actions.favorites_read = Some((backend.clone(), done_rx));
        });
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.session_actions.favorites_ready);
        assert!(rt.state.session_actions.favorites_refresh_needed);
        assert_eq!(rt.state.session_actions.favorites_retry_attempts, attempt);
        assert!(rt.state.session_actions.favorites_retry_after.is_some());
        let wake = rt
            .wake_deadline()
            .expect("transient failure must schedule wake_after timer via tx");
        let scheduled_secs = wake - rt.clock;
        assert!(
            scheduled_secs > expected_secs - 0.5 && scheduled_secs <= expected_secs + 0.5,
            "attempt {attempt} wake_after must match backoff ({expected_secs}s), got {scheduled_secs}s"
        );
        assert!(
            rt.state.session_actions.favorites_read.is_none(),
            "must wait until backoff deadline before dispatching retry"
        );

        // Once due, advancing the runtime clock past the scheduled wake spawns the retry read.
        rt.update(|s, _| {
            s.session_actions.favorites_retry_after =
                Some(codenomad_client::runtime::Instant::now() - Duration::from_secs(1));
        });
        rt.frame(expected_secs + 0.1);
        assert!(
            rt.state.session_actions.favorites_read.is_some(),
            "due retry attempt {attempt} must spawn a new favorites read"
        );
    }

    // One more transient failure after hitting the cap must park without further retries.
    let (done_tx, done_rx) = codenomad_client::bounded(1);
    let _ = done_tx.try_send(Err(FavoritesReadError::Transient));
    rt.update(|s, _| {
        s.session_actions.favorites_read = Some((backend.clone(), done_rx));
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.session_actions.favorites_refresh_needed);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert_eq!(
        rt.state.session_actions.favorites_retry_attempts,
        FAVORITES_MAX_RETRY_ATTEMPTS
    );
    assert!(rt.state.session_actions.favorites_read.is_none());
    assert!(
        rt.wake_deadline().is_none(),
        "parked retry cap must not schedule wake_after"
    );

    // Explicit demand (enabling Favorites-only while not ready) unparks and resets retry attempts.
    rt.update(|s, tx| {
        toggle_favorites_only(s, tx);
        let _ = poll(s, tx);
    });
    assert_eq!(rt.state.session_actions.favorites_retry_attempts, 0);
    assert!(rt.state.session_actions.favorites_read.is_some());

    // Success resets backoff state and marks favorites ready.
    let (ok_tx, ok_rx) = codenomad_client::bounded(1);
    let _ = ok_tx.try_send(Ok(SessionFavoritesSnapshot {
        source: "srv-a".into(),
        revision: 1,
        records: HashSet::from(["first".into()]),
    }));
    rt.update(|s, tx| {
        s.session_actions.favorites_retry_attempts = 3;
        s.session_actions.favorites_retry_after =
            Some(codenomad_client::runtime::Instant::now() + Duration::from_secs(10));
        s.session_actions.favorites_read = Some((backend.clone(), ok_rx));
        let _ = poll(s, tx);
    });
    assert!(rt.state.session_actions.favorites_ready);
    assert_eq!(rt.state.session_actions.favorites_retry_attempts, 0);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert!(is_favorite(&rt.state, "first"));

    // Requesting a refresh (as invalidation/stateChanged does) resets backoff and retries.
    rt.update(|s, tx| {
        s.session_actions.favorites_retry_attempts = FAVORITES_MAX_RETRY_ATTEMPTS;
        s.session_actions.favorites_retry_after =
            Some(codenomad_client::runtime::Instant::now() + Duration::from_secs(30));
        s.session_actions.request_favorites_refresh();
        let _ = poll(s, tx);
    });
    assert_eq!(rt.state.session_actions.favorites_retry_attempts, 0);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert!(rt.state.session_actions.favorites_read.is_some());

    // Scope reset clears retry state, read flight, and ready/attempted flags.
    rt.update(|s, tx| {
        s.session_actions.favorites_retry_attempts = 2;
        s.session_actions.favorites_retry_after =
            Some(codenomad_client::runtime::Instant::now() + Duration::from_secs(10));
        if let Some(l) = s.screen.launcher_mut() {
            l.connection_generation += 1;
            l.sessions.clear();
        }
        let _ = poll(s, tx);
    });
    assert!(!rt.state.session_actions.favorites_ready);
    assert!(!rt.state.session_actions.favorites_attempted);
    assert_eq!(rt.state.session_actions.favorites_retry_attempts, 0);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert!(rt.state.session_actions.favorites_read.is_none());
    drop(pending_listener);
}

#[test]
fn permanent_and_unauthorized_favorites_errors_park_without_retrying_or_looping() {
    let mut rt = chat_runtime_with_sidebar("http://127.0.0.1:9/");
    let backend = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();

    // Non-transient error (400/403/404 or parse error) must park immediately without retry.
    let (perm_tx, perm_rx) = codenomad_client::bounded(1);
    let _ = perm_tx.try_send(Err(FavoritesReadError::Permanent));
    rt.update(|s, tx| {
        s.session_actions.scope_key = Some((backend.base.clone(), project.id.clone(), 0));
        s.session_actions.favorites_attempted = true;
        s.session_actions.favorites_read = Some((backend.clone(), perm_rx));
        let _ = poll(s, tx);
    });
    assert!(!rt.state.session_actions.favorites_ready);
    assert!(!rt.state.session_actions.favorites_refresh_needed);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert_eq!(rt.state.session_actions.favorites_retry_attempts, 0);
    assert!(rt.state.session_actions.favorites_read.is_none());
    assert!(rt.wake_deadline().is_none());

    // HTTP 401 must NOT set favorites_refresh_needed or clear backoff, and must not hot-loop
    // even when active_scope remains unchanged (matching wasm32 pairing::observe behavior).
    let (unauth_tx, unauth_rx) = codenomad_client::bounded(1);
    let _ = unauth_tx.try_send(Err(FavoritesReadError::Unauthorized));
    rt.update(|s, tx| {
        s.session_actions.favorites_retry_attempts = 2;
        s.session_actions.favorites_refresh_needed = true;
        s.session_actions.favorites_read = Some((backend.clone(), unauth_rx));
        let _ = poll(s, tx);
    });
    assert!(!rt.state.session_actions.favorites_refresh_needed);
    assert!(rt.state.session_actions.favorites_retry_after.is_none());
    assert_eq!(
        rt.state.session_actions.favorites_retry_attempts, 2,
        "401 must not clear backoff attempts"
    );
    assert!(rt.state.session_actions.favorites_read.is_none());

    // Keep active_scope intact (simulating wasm32) and poll repeatedly: zero re-dispatches.
    for _ in 0..3 {
        rt.update(|s, tx| {
            if let Some(l) = s.screen.launcher_mut() {
                l.authentication_required = false;
            }
            let _ = poll(s, tx);
        });
        assert!(
            rt.state.session_actions.favorites_read.is_none(),
            "401 must not trigger a hot retry loop when active_scope stays intact"
        );
    }
}

#[test]
fn favorites_retries_pause_while_offline_or_sidebar_hidden() {
    let mut rt = chat_runtime_with_sidebar("http://127.0.0.1:9/");
    let backend = rt
        .state
        .screen
        .launcher()
        .unwrap()
        .connection
        .clone()
        .unwrap();
    let project = rt.state.screen.launcher().unwrap().project.clone().unwrap();

    // While offline (stream_offline or even workspace_stream_generation), due retries do not fire.
    rt.update(|s, tx| {
        s.session_actions.scope_key = Some((backend.base.clone(), project.id.clone(), 0));
        s.session_actions.favorites_attempted = true;
        s.session_actions.favorites_refresh_needed = true;
        s.stream_offline = true;
        let _ = poll(s, tx);
    });
    assert!(rt.state.session_actions.favorites_read.is_none());
    assert!(rt.wake_deadline().is_none());

    rt.update(|s, tx| {
        s.stream_offline = false;
        if let Some(l) = s.screen.launcher_mut() {
            l.workspace_stream_generation = 2;
        }
        let _ = poll(s, tx);
    });
    assert!(
        rt.state.session_actions.favorites_read.is_none(),
        "disconnected catalogue stream generation must suppress favorites retries"
    );

    // While sidebar is hidden (even when favorites_ready is already true), refreshes/retries pause.
    rt.update(|s, tx| {
        if let Some(l) = s.screen.launcher_mut() {
            l.workspace_stream_generation = 1;
        }
        s.session_actions.favorites_ready = true;
        s.session_actions.favorites_refresh_needed = true;
        crate::shell::panels::toggle(s, 0, tx);
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.shell.visible(0), "sidebar should now be hidden");
    rt.update(|s, tx| {
        let _ = poll(s, tx);
    });
    assert!(
        rt.state.session_actions.favorites_read.is_none(),
        "hidden sidebar must not fire favorites refreshes or retries when already ready"
    );
    assert!(
        rt.state.session_actions.favorites_refresh_needed,
        "pending refresh must stay latched while sidebar is hidden"
    );

    // Reopening the sidebar immediately dispatches the latched refresh.
    rt.update(|s, tx| {
        crate::shell::panels::toggle(s, 0, tx);
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.shell.visible(0));
    rt.update(|s, tx| {
        let _ = poll(s, tx);
    });
    assert!(
        rt.state.session_actions.favorites_read.is_some(),
        "reopening sidebar must dispatch latched favorites refresh"
    );
}
