use std::time::Duration;

use codenomad_client::{bounded, http::random_uuid_v4};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::watch,
};

use super::discover::{request as ask, tabs};
use super::lease::{RENEW, hold_retry_delay, maintain, serve, serve_retry_delay};
use super::{ViewHold, docked_target, sync, target};
use crate::{State, backend::Backend, platform};

fn shown(base: &str) -> State {
    let mut l = crate::launcher::Launcher::fixture();
    l.set_fixture_host(platform::LocalHost::fixture(|| {
        platform::ManagedRenewal::Denied
    }));
    shown_by(l, base)
}

fn shown_by(mut l: crate::launcher::Launcher, base: &str) -> State {
    let mut s = crate::init();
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
    let page = super::super::PreviewKey::new(super::super::active_tab_key(&s), session);
    let mut entry = super::super::SessionPreview::new("http://localhost:3000/".into(), false);
    entry.open = true;
    s.preview.sessions.insert(page.clone(), entry);
    // Without a native parent the renderer fails synchronously.
    super::super::native_browser_views::prepare(&mut s, &page);
    assert!(
        super::super::native_browser_views::platform(&s, &page)
            .and_then(super::super::PreviewHost::unavailable_key)
            .is_some()
    );
    sync(&mut s);
    let (_, hold) = s.preview.native_browser_hold.0.first().unwrap();
    assert_eq!(*hold.0.as_ref().unwrap().status.borrow(), (true, false));
    assert!(s.preview.sessions[&page].open);

    let mut next = target(&s).unwrap();
    next.session = "ses_second".into();
    crate::workspace::bound(&mut s, &next);
    s.composer.picker.bind(next);
    sync(&mut s);
    assert!(docked_target(&s, &page, |_| true).is_none());
}

/// Two tabs showing one conversation of one workspace, each with its own hold. The second is
/// active.
fn two_held_tabs() -> State {
    let mut s = shown("http://127.0.0.1:9/");
    s.phase = crate::Phase::Ready;
    let backend = target(&s).unwrap();
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    crate::workspace::new_tab(&mut s, &mut rune::Tx::default());
    let launcher = s.screen.launcher_mut().unwrap();
    launcher.connection = Some(backend.clone());
    launcher.project = Some(project.clone());
    crate::workspace::opened(&mut s, &project);
    crate::workspace::bound(&mut s, &backend);
    s.composer.picker.bind(backend.clone());
    s.show_chat();
    let holds = &mut s.preview.native_browser_hold;
    holds.seed_passive_hold_for_test("tab-0", backend.clone());
    holds.seed_passive_hold_for_test("tab-1", backend);
    s
}

#[test]
fn each_tab_hold_serves_its_own_page_of_a_conversation() {
    let mut s = two_held_tabs();
    let backend = target(&s).unwrap();
    let pages = ["tab-0", "tab-1"].map(|tab| super::super::PreviewKey::new(tab, "ses_first"));
    let entry = super::super::SessionPreview::new("http://localhost:3000/".into(), false);
    s.preview.sessions.insert(pages[1].clone(), entry);
    // The background tab keeps its hold through the reconciliations of the other one.
    let until = std::time::Instant::now() + Duration::from_secs(60);
    s.preview
        .native_browser_hold
        .set_recent_activity_for_test("ses_first", Some(until));
    let bridge = super::super::native_browser_bridge::Bridge::attach(s.wake.clone());
    let delivery = bridge.delivery();
    s.preview.native_browser_bridge = Some(bridge);
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (960.0, 640.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(super::super::detached::detach_active);
    assert!(super::super::detached::is_detached(&rt.state, &pages[1]));
    for page in &pages {
        let command = serde_json::json!({
            "method": "browser.execute",
            "deadline": u64::MAX,
            "params": {
                "sessionID": "ses_first",
                "command": {"action": "open", "url": format!("http://localhost:3000/{}", page.tab)},
            },
        });
        let (_stop, stopped) = bounded(1);
        let mut answer =
            std::pin::pin!(delivery.from_relay(&page.tab, &backend, &command, stopped));
        // The first poll sends the command; the application serves it on its next turn.
        platform::block_on(std::future::poll_fn(|cx| {
            let _ = answer.as_mut().poll(cx);
            std::task::Poll::Ready(())
        }));
        rt.update(|s, tx| {
            let _ = super::super::native_browser_bridge::poll(s, tx);
        });
    }
    for page in &pages {
        assert_eq!(
            rt.state.preview.sessions[page].target_url,
            format!("http://localhost:3000/{}", page.tab)
        );
    }
}

#[test]
fn an_asked_tab_is_held_for_a_conversation_it_does_not_show() {
    let mut s = two_held_tabs();
    let listed = tabs(&s, "ses_other", &["ws-1"]);
    let listed: Vec<_> = listed
        .iter()
        .map(|row| (row["tab"].as_str().unwrap(), row["active"] == true))
        .collect();
    assert_eq!(listed, [("tab-0", false), ("tab-1", true)]);
    assert!(tabs(&s, "ses_other", &["ws-elsewhere"]).is_empty());

    assert!(ask(&mut s, "ses_other", "tab-0", "ws-1"));
    let asked = super::super::PreviewKey::new("tab-0", "ses_other");
    assert!(docked_target(&s, &asked, |_| true).is_some());
    assert_eq!(super::super::active_tab_key(&s), "tab-1");
    assert_eq!(target(&s).unwrap().session, "ses_first");
    // The next reconciliations keep it, and a tab that is gone takes nothing.
    sync(&mut s);
    assert!(docked_target(&s, &asked, |_| true).is_some());
    assert!(!ask(&mut s, "ses_other", "tab-9", "ws-1"));
    assert!(!ask(&mut s, "ses_other", "tab-0", "ws-elsewhere"));
    // Past the 16 conversations a server holds, a refused request is not kept for a later turn.
    for n in 1..16 {
        assert!(ask(&mut s, &format!("ses_{n}"), "tab-0", "ws-1"));
    }
    assert!(!ask(&mut s, "ses_over", "tab-0", "ws-1"));
    let kept = &s.preview.native_browser_hold.1;
    assert!(kept.iter().all(|(_, asked, _)| asked.session != "ses_over"));
}

/// A phone has no local host: its server, reached directly over HTTPS, is another computer.
#[test]
fn a_direct_https_server_is_held_like_another_computer() {
    let phone = |base| shown_by(crate::launcher::Launcher::fixture(), base);
    let remote = phone("https://desk.example:9898/");
    assert!(target(&remote).is_some());
    let ui = remote.workspace.as_ref().unwrap();
    assert_eq!(ui.browser_projects(&remote).count(), 1);
    // A loopback address is only ever held for the local host or behind its relay.
    assert!(target(&phone("http://127.0.0.1:9/")).is_none());
    // As any computer, it lists its tab and takes an agent's request there.
    let mut remote = remote;
    assert_eq!(tabs(&remote, "ses_other", &["ws-1"]).len(), 1);
    assert!(ask(&mut remote, "ses_other", "tab-0", "ws-1"));
}

/// The docked binding serving the first tab's page of `session`.
fn first_tab_target(s: &State, session: &str) -> Option<Backend> {
    let page = super::super::PreviewKey::new("tab-0", session);
    docked_target(s, &page, |_| true)
}

#[test]
fn retargeting_one_hold_releases_its_old_binding() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut s = shown(&format!("http://{}/", listener.local_addr().unwrap()));
        let mut first = target(&s).unwrap();
        let mut hold = ViewHold::default();
        hold.sync(Some(first.clone()), None, (false, false));
        let (put, body) = request(&listener).await;
        assert_eq!(body["sessionId"], "ses_first");
        let old = put.strip_prefix("PUT ").unwrap();
        s.stream_offline = true;
        hold.sync(target(&s), None, (false, false));
        assert_eq!(request(&listener).await.0, format!("DELETE {old}"));

        s.stream_offline = false;
        hold.sync(target(&s), None, (false, false));
        let (put, _) = request(&listener).await;
        first.session = "ses_second".into();
        crate::workspace::bound(&mut s, &first);
        s.composer.picker.bind(first);
        hold.sync(target(&s), None, (false, false));
        let (a, b) = (request(&listener).await, request(&listener).await);
        assert!([&a.0, &b.0].contains(&&put.replacen("PUT ", "DELETE ", 1)));
        assert_eq!(
            if a.0.starts_with("PUT ") { a.1 } else { b.1 }["sessionId"],
            "ses_second"
        );

        s.screen.launcher_mut().unwrap().connection =
            Some(Backend::unauthenticated("https://remote.invalid/").unwrap());
        hold.sync(target(&s), None, (false, false));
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
        let mut second = first_tab_target(&s, "ses_mission").unwrap();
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
        assert!(first_tab_target(&s, "ses_mission").is_some());
        assert!(first_tab_target(&s, "ses_first").is_none());
        assert!(first_tab_target(&s, "ses_unknown").is_none());
        s.stream_offline = true;
        assert!(first_tab_target(&s, "ses_mission").is_none());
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
        hold.sync(target(&s), None, (false, false));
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
        let (priority, status) = watch::channel((false, true));
        let id = random_uuid_v4().unwrap();
        let task = tokio::spawn(async move {
            maintain(&backend, &id, None, rx, Duration::from_millis(50), status).await
        });
        let put = request(&listener).await;
        assert_eq!(request(&listener).await, put);
        priority.send((true, false)).unwrap();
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
    let page = super::super::PreviewKey::new(super::super::active_tab_key(&s), "ses_first");
    s.preview.sessions.insert(
        page.clone(),
        super::super::SessionPreview::new("http://localhost:3000/".into(), false),
    );
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (960.0, 640.0),
        rune::Env::new(true, 1.0),
    );
    rt.update(super::super::detached::detach_active);
    assert!(super::super::detached::is_detached(&rt.state, &page));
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
        let task = tokio::spawn(async move { serve(&serve_backend, &serve_id, rx, None).await });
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
