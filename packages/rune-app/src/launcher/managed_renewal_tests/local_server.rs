//! A window whose local server is lost, replaced or not the one in use.
use super::*;

fn remote_selection(backend: Backend) -> saved_server::Selection {
    saved_server::Selection::fixture_connected(
        serde_json::from_value(serde_json::json!({
            "id": "remote", "name": "LAN", "baseUrl": "https://lan.example",
        }))
        .unwrap(),
        backend,
        "srv-remote".into(),
    )
}

fn saved_tab(s: &mut crate::State, session: &str) {
    let mut ui = crate::workspace::Ui::new();
    ui.fixture_hydrate(crate::workspace::Snapshot {
        revision: 1,
        saved_at: 1,
        panel_widths: [None; 2],
        file_wrap: None,
        tabs: vec![crate::workspace::Tab::Workspace(
            crate::workspace::Workspace {
                backend_id: None,
                server_id: Some("srv-managed".into()),
                folder: "/proj".into(),
                project_name: None,
                temporary: false,
                occurrence: 0,
                workspace_id: Some("ws-old".into()),
                active_session_id: Some(session.into()),
                drafts: Default::default(),
                attachment_drafts: Default::default(),
                attachment_parts: Default::default(),
                view: Default::default(),
            },
        )],
        active: Some(0),
    });
    ui.fixture_ready();
    s.workspace = Some(ui);
}

/// A window showing a conversation whose local server, on another port, was replaced.
async fn replaced_server_window() -> (
    rune::Runtime<crate::State>,
    Arc<tokio::sync::Notify>,
    tokio::task::JoinHandle<()>,
) {
    let renewed = "renewed_session_token_012345678901234567890";
    let (base, server) = spawn_renewal_server(
        "srv-managed",
        "codenomad_session_test=renewed_session_token_012345678901234567890",
    )
    .await;
    let lost = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
    let host = crate::platform::LocalHost::fixture(move || {
        match Backend::connect_with_session_cookie(&base, "codenomad_session_test", renewed) {
            Ok(backend) => crate::platform::ManagedRenewal::Renewed(backend),
            Err(_) => crate::platform::ManagedRenewal::Denied,
        }
    });
    let signals = host.signals();

    let mut s = crate::init();
    saved_tab(&mut s, "ses-1");
    let (mut l, wake_notify) = launcher_with_wake();
    l.connection = Some(lost);
    l.server_id = Some("srv-managed".into());
    l.host = Some(host);
    l.project = Some(Project {
        id: "ws-old".into(),
        path: "/proj".into(),
        temporary: false,
    });
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(l)),
    };
    let rt = rune::Runtime::new(s, crate::view, (1000.0, 800.0), rune::Env::new(false, 1.0));
    signals.changed.store(true, Ordering::SeqCst);
    signals.replaced.store(true, Ordering::SeqCst);
    (rt, wake_notify, server)
}

#[test]
fn a_replaced_local_server_opens_the_conversation_again_without_retry() {
    crate::platform::block_on(async {
        let (mut rt, wake_notify, server) = replaced_server_window().await;
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        assert!(rt.state.phase == Phase::Reconnecting);
        wait_launcher(&mut rt, &wake_notify, "reattach", |l| {
            l.managed_renewal.is_some()
        })
        .await;
        // The job that opens the folder again is running and the conversation stays on screen.
        assert!(!rt.state.screen.is_launcher());
        assert!(rt.state.screen.launcher().unwrap().pending);
        assert!(rt.state.phase == Phase::Reconnecting);
        server.abort();
    });
}

#[test]
fn a_reopening_waits_for_the_job_in_flight() {
    crate::platform::block_on(async {
        let (mut rt, wake_notify, server) = replaced_server_window().await;
        let (job, result) = codenomad_client::bounded(1);
        let l = rt.state.screen.launcher_mut().unwrap();
        l.pending = true;
        l.result = Some(result);
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        wait_launcher(&mut rt, &wake_notify, "reattach", |l| {
            l.managed_renewal.is_some()
        })
        .await;
        let l = rt.state.screen.launcher_mut().unwrap();
        assert_eq!(l.lost_projects.get("ws-old"), Some(&true));
        assert!(l.rebind_after_send.is_none());
        assert!(!rt.state.screen.is_launcher());
        // Another folder is on screen when the job ends: it is left alone.
        let l = rt.state.screen.launcher_mut().unwrap();
        l.project.as_mut().unwrap().id = "ws-other".into();
        job.send(Err("rune.list_error".into())).await.unwrap();
        wait_launcher(&mut rt, &wake_notify, "the job's end", |l| {
            l.result.is_some()
        })
        .await;
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        let l = rt.state.screen.launcher_mut().unwrap();
        assert!(!l.pending);
        l.project.as_mut().unwrap().id = "ws-old".into();
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        assert!(rt.state.screen.launcher().unwrap().pending);
        server.abort();
    });
}

#[test]
fn a_replacement_stays_due_while_the_window_is_on_a_remote_server() {
    crate::platform::block_on(async {
        let (mut rt, _, server) = replaced_server_window().await;
        let remote = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        rt.update(|s, tx| {
            let l = s.screen.launcher_mut().unwrap();
            l.saved_server = Some(remote_selection(remote.clone()));
            l.connection = Some(remote.clone());
            l.server_unavailable = true;
            // Retry there is not about the local server.
            assert!(!crate::launcher::retry_local_server(s));
            let l = s.screen.launcher_mut().unwrap();
            l.authentication_required = true;
            crate::launcher::poll::apply_connected(
                s,
                remote.clone(),
                None,
                "srv-remote".into(),
                None,
                tx,
            );
        });
        let l = rt.state.screen.launcher().unwrap();
        assert!(l.lost_projects.is_empty());
        let signals = l.host.as_ref().unwrap().signals();
        assert!(signals.replaced.load(Ordering::SeqCst));
        server.abort();
    });
}

#[test]
fn a_local_server_that_stays_away_leaves_the_text_with_retry() {
    crate::platform::block_on(async {
        let lost = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = calls.clone();
        let host = crate::platform::LocalHost::fixture(move || {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            crate::platform::ManagedRenewal::Unavailable
        });
        let signals = host.signals();
        let mut s = crate::init();
        let (mut l, wake_notify) = launcher_with_wake();
        l.connection = Some(lost);
        l.host = Some(host);
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(l)),
        };
        let mut rt =
            rune::Runtime::new(s, crate::view, (1000.0, 800.0), rune::Env::new(false, 1.0));

        signals.changed.store(true, Ordering::SeqCst);
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        wait_launcher(&mut rt, &wake_notify, "reattach", |l| {
            l.managed_renewal.is_some()
        })
        .await;
        assert!(rt.state.phase == Phase::Failed);
        assert!(!crate::shell::launcher_replaces_project(&rt.state));
        // Home has no project header to say it: Retry there tries again.
        rt.update(|s, _| s.show_launcher());
        rt.frame(1.0 / 60.0);
        rt.click("connection-retry");
        wait_launcher(&mut rt, &wake_notify, "retry", |l| {
            l.managed_renewal.is_some()
        })
        .await;
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    });
}

#[test]
fn a_window_on_a_remote_server_ignores_the_local_one() {
    crate::platform::block_on(async {
        let remote = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_ref = calls.clone();
        let host = crate::platform::LocalHost::fixture(move || {
            calls_ref.fetch_add(1, Ordering::SeqCst);
            crate::platform::ManagedRenewal::Unavailable
        });
        let signals = host.signals();
        let mut s = crate::init();
        let (mut l, _) = launcher_with_wake();
        l.connection = Some(remote.clone());
        l.host = Some(host);
        l.saved_server = Some(remote_selection(remote.clone()));
        // Nor does a refusal by the remote server.
        assert!(!l.start_managed_renewal(&remote));
        s.screen = crate::Screen::Chat {
            launcher: Some(Box::new(l)),
        };
        let mut rt =
            rune::Runtime::new(s, crate::view, (1000.0, 800.0), rune::Env::new(false, 1.0));

        signals.changed.store(true, Ordering::SeqCst);
        rt.update(|s, tx| {
            let _ = poll(s, tx);
        });
        assert!(
            rt.state
                .screen
                .launcher()
                .unwrap()
                .managed_renewal
                .is_none()
        );
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        // The news waits for the local server to be chosen again.
        assert!(signals.changed.load(Ordering::SeqCst));
    });
}
