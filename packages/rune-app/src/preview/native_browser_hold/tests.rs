use std::time::Duration;

use codenomad_client::{
    bounded,
    http::random_uuid_v4,
    native_browser::{Elsewhere, HoldState},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::{Notify, watch},
};

use super::lease::{Link, RENEW, hold_retry_delay, maintain, serve, serve_retry_delay};
use super::{ViewHold, docked_target, sync, target};
use crate::{State, backend::Backend, platform};

fn shown(base: &str) -> State {
    let mut s = crate::init();
    let mut l = crate::launcher::Launcher::fixture();
    l.set_fixture_host(platform::LocalHost::fixture(|| {
        platform::ManagedRenewal::Denied
    }));
    let project = crate::catalog::Project {
        id: "ws-1".into(),
        path: "/project".into(),
        temporary: false,
    };
    let mut backend = Backend::unauthenticated(base).unwrap();
    l.connection = Some(backend.clone());
    l.project = Some(project.clone());
    s.screen = crate::Screen::Chat {
        launcher: Some(Box::new(l)),
    };
    let mut ui = crate::workspace::Ui::new();
    ui.mark_ready();
    s.workspace = Some(ui);
    crate::workspace::opened(&mut s, &project);
    backend.workspace = project.id;
    backend.session = "ses_first".into();
    crate::workspace::bound(&mut s, &backend);
    s.composer.picker.bind(backend);
    s
}

async fn request(listener: &TcpListener) -> (String, serde_json::Value) {
    let (socket, _) = tokio::time::timeout(Duration::from_secs(3), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut socket = BufReader::new(socket);
    let mut request = String::new();
    socket.read_line(&mut request).await.unwrap();
    let mut length = 0;
    loop {
        let mut line = String::new();
        assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
        if line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    let mut body = vec![0; length];
    socket.read_exact(&mut body).await.unwrap();
    socket
        .get_mut()
        .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
        .await
        .unwrap();
    (
        request.trim_end().into(),
        serde_json::from_slice(&body).unwrap_or_default(),
    )
}

#[test]
fn deleting_the_active_session_keeps_an_independent_hold_at_the_same_url() {
    let mut s = shown("http://127.0.0.1:9/");
    let origin = s
        .workspace
        .as_ref()
        .unwrap()
        .active_binding()
        .unwrap()
        .clone();
    let mut other = Backend::unauthenticated(&origin.base).unwrap();
    other.session = origin.session.clone();
    let holds = &mut s.preview.native_browser_hold;
    holds.seed_passive_hold_for_test("origin", origin);
    holds.seed_passive_hold_for_test("other", other);

    (s.workspace_hooks.chat().note_session_deleted)(&mut s);

    let holds = &s.preview.native_browser_hold.0;
    assert_eq!(holds.len(), 1);
    assert_eq!(holds[0].0, "other");
}

#[test]
fn a_failed_guest_keeps_its_error_without_protecting_the_hold() {
    let mut s = shown("http://127.0.0.1:9/");
    let session = "ses_first";
    let tab = super::super::active_tab_key(&s);
    s.preview
        .owners
        .request(session, super::super::MAIN_WINDOW_ID, &tab, None);
    s.preview.sessions.insert(
        session.into(),
        super::super::SessionPreview::new("http://localhost:3000/".into(), false),
    );
    // Without a native parent the renderer fails synchronously.
    super::super::native_browser_views::prepare(&mut s, session);
    assert!(
        super::super::native_browser_views::platform(&s, session)
            .and_then(super::super::PreviewHost::unavailable_key)
            .is_some()
    );
    sync(&mut s);
    let (_, hold) = s.preview.native_browser_hold.0.first().unwrap();
    let state = hold.0.as_ref().unwrap().status.borrow().clone();
    assert_eq!((state.idle, state.has_preview), (true, false));
    assert!(s.preview.owners.get(session).is_some());

    let mut next = target(&s).unwrap();
    next.session = "ses_second".into();
    crate::workspace::bound(&mut s, &next);
    s.composer.picker.bind(next);
    sync(&mut s);
    assert!(docked_target(&s, session, |_| true).is_none());
}

#[test]
fn retargeting_one_hold_releases_its_old_binding() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut s = shown(&format!("http://{}/", listener.local_addr().unwrap()));
        let mut first = target(&s).unwrap();
        let mut hold = ViewHold::default();
        hold.sync(Some(first.clone()), None, HoldState::default(), &s.wake);
        let (put, body) = request(&listener).await;
        assert_eq!(body["sessionId"], "ses_first");
        let old = put.strip_prefix("PUT ").unwrap();
        s.stream_offline = true;
        hold.sync(target(&s), None, HoldState::default(), &s.wake);
        assert_eq!(request(&listener).await.0, format!("DELETE {old}"));

        s.stream_offline = false;
        hold.sync(target(&s), None, HoldState::default(), &s.wake);
        let (put, _) = request(&listener).await;
        first.session = "ses_second".into();
        crate::workspace::bound(&mut s, &first);
        s.composer.picker.bind(first);
        hold.sync(target(&s), None, HoldState::default(), &s.wake);
        let (a, b) = (request(&listener).await, request(&listener).await);
        assert!([&a.0, &b.0].contains(&&put.replacen("PUT ", "DELETE ", 1)));
        assert_eq!(
            if a.0.starts_with("PUT ") { a.1 } else { b.1 }["sessionId"],
            "ses_second"
        );

        s.screen.launcher_mut().unwrap().connection =
            Some(Backend::unauthenticated("https://remote.invalid/").unwrap());
        hold.sync(target(&s), None, HoldState::default(), &s.wake);
        assert!(request(&listener).await.0.starts_with("DELETE "));
        s.screen.show_launcher();
        assert!(target(&s).is_none());
    });
}

#[test]
fn background_activity_keeps_its_hold_and_switching_releases_an_unused_one() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut s = shown(&format!("http://{}/", listener.local_addr().unwrap()));
        sync(&mut s);
        let (first, body) = request(&listener).await;
        assert_eq!(body["sessionId"], "ses_first");
        assert_eq!(body["idle"], true);

        crate::workspace::fixture_session_marker(
            &mut s,
            "ses_mission",
            None,
            crate::workspace::SessionRowStatus::Working,
        );
        sync(&mut s);
        let (mission, body) = request(&listener).await;
        assert_eq!(body["sessionId"], "ses_mission");
        assert_eq!(body["idle"], false);
        let (mut second, _) = docked_target(&s, "ses_mission", |_| true).unwrap();
        second.session = "ses_second".into();
        crate::workspace::bound(&mut s, &second);
        s.composer.picker.bind(second);
        sync(&mut s);
        let requests = [request(&listener).await, request(&listener).await];
        assert!(
            requests
                .iter()
                .any(|(line, _)| line == &first.replacen("PUT ", "DELETE ", 1))
        );
        let second = &requests
            .iter()
            .find(|(_, body)| body["sessionId"] == "ses_second")
            .unwrap()
            .0;
        assert!(docked_target(&s, "ses_mission", |_| true).is_some());
        assert!(docked_target(&s, "ses_first", |_| true).is_none());
        assert!(docked_target(&s, "ses_unknown", |_| true).is_none());
        s.stream_offline = true;
        assert!(docked_target(&s, "ses_mission", |_| true).is_none());
        sync(&mut s);
        let mut releases = Vec::new();
        for _ in 0..2 {
            releases.push(request(&listener).await.0);
        }
        for put in [&mission, second] {
            assert!(releases.contains(&put.replacen("PUT ", "DELETE ", 1)));
        }
    });
}

#[test]
fn a_saved_server_project_is_held_behind_the_local_relay() {
    use codenomad_client::settings::servers::{RemoteServerProfile, admit_profile};
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let host_base = format!("http://{}/", listener.local_addr().unwrap());
        let profile = RemoteServerProfile {
            id: "a".into(),
            name: "Buildbox".into(),
            base_url: "https://buildbox.test".into(),
            skip_tls_verify: false,
            tls_pin: None,
            ssh: None,
            extra: Default::default(),
        };
        let host = Backend::unauthenticated(&host_base).unwrap();
        let admitted = profile.clone();
        let admission = tokio::spawn(async move { admit_profile(&host, &admitted).await.unwrap() });
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = [0u8; 2048];
        let _ = socket.read(&mut head).await.unwrap();
        let meta = r#"{"serverId":"server-a","apiContract":1}"#;
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nX-CodeNomad-Backend-Authority: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{meta}",
            "a".repeat(43),
            meta.len()
        );
        socket.write_all(reply.as_bytes()).await.unwrap();
        let mut relayed = admission.await.unwrap();

        let mut s = shown(&host_base);
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let launcher = s.screen.launcher_mut().unwrap();
        launcher.saved_server = Some(crate::launcher::saved_server::Selection::fixture_connected(
            profile,
            relayed.clone(),
            "server-a".into(),
        ));
        launcher.connection = Some(relayed.clone());
        crate::workspace::opened(&mut s, &project);
        relayed.workspace = project.id;
        relayed.session = "ses_remote".into();
        crate::workspace::bound(&mut s, &relayed);
        s.composer.picker.bind(relayed);

        let mut hold = ViewHold::default();
        hold.sync(target(&s), None, HoldState::default(), &s.wake);
        let (put, body) = request(&listener).await;
        assert!(
            put.starts_with("PUT /api/backends/a/api/native-browser/holds/"),
            "{put}"
        );
        assert_eq!(body["sessionId"], "ses_remote");
    });
}

#[test]
fn lease_renews_with_same_id_and_waits_for_the_last_put_before_release() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = target(&shown(&format!(
            "http://{}/",
            listener.local_addr().unwrap()
        )))
        .unwrap();
        let (tx, rx) = bounded(1);
        let (priority, status) = watch::channel(HoldState {
            has_preview: true,
            ..Default::default()
        });
        let link = Link {
            status,
            answer: watch::channel(Default::default()).0,
            renew: Default::default(),
            wake: std::sync::Arc::new(|| {}),
        };
        let id = random_uuid_v4().unwrap();
        let task = tokio::spawn(async move {
            maintain(&backend, &id, rx, Duration::from_millis(50), link).await
        });
        let put = request(&listener).await;
        assert_eq!(request(&listener).await, put);
        priority
            .send(HoldState {
                idle: true,
                ..Default::default()
            })
            .unwrap();
        let (renew, body) = request(&listener).await;
        assert_eq!(renew, put.0);
        assert_eq!(
            (body["idle"].as_bool(), body["hasPreview"].as_bool()),
            (Some(true), Some(false))
        );
        tx.close();
        assert_eq!(
            request(&listener).await.0,
            put.0.replacen("PUT ", "DELETE ", 1)
        );
        task.await.unwrap();
        assert_eq!(RENEW.as_secs(), 15);
    });
}

#[test]
fn floating_preview_holds_alone_and_refuses_the_agent_as_soon_as_authority_is_lost() {
    let mut s = shown("http://127.0.0.1:9/");
    s.preview.sessions.insert(
        "ses_first".into(),
        super::super::SessionPreview::new("http://localhost:3000/".into(), false),
    );
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (960.0, 640.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(super::super::detached::detach_active);
    assert!(super::super::detached::is_detached(&rt.state, "ses_first"));
    assert_eq!(
        super::super::detached::hold_target(&rt.state).map(|b| b.session),
        Some("ses_first".to_owned())
    );
    // Floating and docked routing share the conversation's hold.
    sync(&mut rt.state);
    assert_eq!(rt.state.preview.native_browser_hold.0.len(), 1);

    // A disconnect seen earlier in the turn refuses requests before the hold is refreshed.
    rt.state.stream_offline = true;
    assert!(super::super::detached::hold_target(&rt.state).is_none());
    // Reconnecting with the same binding reacquires it.
    rt.state.stream_offline = false;
    assert!(super::super::detached::hold_target(&rt.state).is_some());
    rt.update(super::super::detached::redock);
}

#[test]
fn closing_window_sends_release_before_returning() {
    let listener = platform::block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let base = format!("http://{}/", listener.local_addr().unwrap());
    let mut s = shown(&base);
    sync(&mut s);
    let (put, _) = platform::block_on(request(&listener));
    let (tx, rx) = bounded(1);
    platform::spawn(async move {
        let _ = tx.send(request(&listener).await).await;
    });
    s.preview.native_browser_hold.close();
    assert_eq!(
        rx.recv_blocking().unwrap().0,
        put.replacen("PUT ", "DELETE ", 1)
    );
}

#[test]
fn a_preview_moves_to_the_computer_that_asks_and_closes_on_the_other() {
    use super::super::{MAIN_WINDOW_ID, active_tab_key, session, toggle_active_session};
    const SESSION: &str = "ses_first";
    let office = || {
        Some(Elsewhere {
            computer: "OFFICE".into(),
            url: "http://localhost:4100/shop".into(),
            title: "Shop".into(),
        })
    };
    let mut s = shown("http://127.0.0.1:9/");
    let backend = target(&s).unwrap();
    let holds = &mut s.preview.native_browser_hold;
    holds.seed_passive_hold_for_test("tab", backend);
    holds.answer_for_test(SESSION, None, office());
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (960.0, 640.0),
        rune::Env::new(true, 1.0),
    );

    // Opening the preview offers the other computer's instead of starting a second one.
    rt.update(toggle_active_session);
    let preview = &rt.state.preview;
    assert!(super::super::is_showing_for_active_session(&rt.state));
    assert!(preview.owners.get(SESSION).is_none());
    // The offer leaves with the page it stands for.
    let holds = &mut rt.state.preview.native_browser_hold;
    holds.answer_for_test(SESSION, None, None);
    session::follow_other_computer(&mut rt.state);
    assert!(!super::super::is_showing_for_active_session(&rt.state));

    let holds = &mut rt.state.preview.native_browser_hold;
    holds.answer_for_test(SESSION, None, office());
    rt.update(toggle_active_session);
    rt.update(session::open_here);
    let preview = &rt.state.preview;
    assert_eq!(
        preview.sessions[SESSION].target_url,
        "http://localhost:4100/shop"
    );
    let owner = preview.owners.get(SESSION).unwrap();
    assert_eq!(owner.window, MAIN_WINDOW_ID);
    assert_eq!(owner.instance_id, active_tab_key(&rt.state));
    let opened = owner.opened;
    // The other computer keeps its page until this one can show it.
    let reported = |s: &State| super::reconcile::state(s, SESSION, true, true).page;
    assert_eq!(reported(&rt.state).unwrap().opened, opened);
    let entry = |s: &mut State, error| s.preview.sessions.get_mut(SESSION).unwrap().error = error;
    entry(&mut rt.state, Some("previews off".into()));
    assert!(reported(&rt.state).is_none());
    entry(&mut rt.state, None);

    // The answer to an earlier renewal does not close the page that just opened here.
    session::follow_other_computer(&mut rt.state);
    assert!(rt.state.preview.owners.get(SESSION).is_some());
    let holds = &mut rt.state.preview.native_browser_hold;
    holds.answer_for_test(SESSION, Some(opened), office());
    session::follow_other_computer(&mut rt.state);
    assert!(rt.state.preview.owners.get(SESSION).is_none());
    assert!(!super::super::is_showing_for_active_session(&rt.state));
}

#[test]
fn only_a_link_to_the_other_computer_itself_opens_in_the_preview() {
    use super::super::host_link;
    let mut s = shown("http://127.0.0.1:9/");
    let link = "http://localhost:4100/shop";
    assert_eq!(host_link(&s, link), None);
    s.screen.launcher_mut().unwrap().connection =
        Some(Backend::unauthenticated("https://office.test/").unwrap());
    assert_eq!(host_link(&s, link).as_deref(), Some(link));
    assert_eq!(host_link(&s, "https://example.org/"), None);
}

#[test]
fn hold_and_serve_back_off_and_cancel_promptly() {
    assert_eq!(hold_retry_delay(RENEW, 0), Duration::from_secs(15));
    assert_eq!(hold_retry_delay(RENEW, 1), Duration::from_secs(15));
    assert_eq!(hold_retry_delay(RENEW, 2), Duration::from_secs(30));
    assert_eq!(hold_retry_delay(RENEW, 3), Duration::from_secs(60));
    assert_eq!(hold_retry_delay(RENEW, 8), Duration::from_secs(60));

    assert_eq!(serve_retry_delay(0), Duration::from_millis(500));
    assert_eq!(serve_retry_delay(1), Duration::from_secs(1));
    assert_eq!(serve_retry_delay(2), Duration::from_secs(2));
    assert_eq!(serve_retry_delay(3), Duration::from_secs(4));
    assert_eq!(serve_retry_delay(4), Duration::from_secs(8));
    assert_eq!(serve_retry_delay(5), Duration::from_secs(16));
    assert_eq!(serve_retry_delay(6), Duration::from_secs(32));
    assert_eq!(serve_retry_delay(10), Duration::from_secs(32));

    platform::block_on(async {
        // `serve` exits immediately when `stopped` closes during its error backoff sleep.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = target(&shown(&format!(
            "http://{}/",
            listener.local_addr().unwrap()
        )))
        .unwrap();
        let (tx, rx) = bounded(1);
        let id = random_uuid_v4().unwrap();
        let serve_backend = backend.clone();
        let serve_id = id.clone();
        let task = tokio::spawn(async move {
            serve(&serve_backend, &serve_id, rx, None, &Notify::new()).await
        });
        // Reply with 500 so `serve` enters its 500ms backoff sleep.
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buf = [0u8; 2048];
        let _ = socket.read(&mut buf).await;
        socket
            .write_all(b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        let started = tokio::time::Instant::now();
        tx.close();
        tokio::time::timeout(Duration::from_millis(250), task)
            .await
            .expect("serve must not wait for backoff sleep on shutdown")
            .unwrap();
        assert!(started.elapsed() < Duration::from_millis(250));
    });
}
