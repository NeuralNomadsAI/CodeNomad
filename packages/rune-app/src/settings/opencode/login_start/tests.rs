use super::*;
use codenomad_client::backend::Backend;
use serde_json::{Value, json};
use std::{cell::RefCell, rc::Rc, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;

struct HttpRequest {
    first: String,
    stream: TcpStream,
}

impl HttpRequest {
    async fn read(listener: &TcpListener) -> Self {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        let header_end = loop {
            let n = stream.read(&mut chunk).await.unwrap();
            assert!(n > 0);
            raw.extend_from_slice(&chunk[..n]);
            if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let head = String::from_utf8_lossy(&raw[..header_end]).into_owned();
        let first = head.lines().next().unwrap_or_default().to_owned();
        let content_len = head
            .lines()
            .find_map(|line| {
                let (name, val) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| val.trim().parse::<usize>().ok())
                    .flatten()
            })
            .unwrap_or(0);
        while raw.len() < header_end + content_len {
            let n = stream.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            raw.extend_from_slice(&chunk[..n]);
        }
        Self { first, stream }
    }

    async fn reply(mut self, status: u16, body: Value) {
        let payload = body.to_string();
        let reason = match status {
            200 => "OK",
            422 => "Unprocessable Entity",
            _ => "ERR",
        };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        );
        self.stream.write_all(response.as_bytes()).await.unwrap();
    }
}

async fn wait_for_request(listener: &TcpListener, expected: &str) -> HttpRequest {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    loop {
        let remaining = deadline
            .checked_duration_since(std::time::Instant::now())
            .expect("timed out waiting for expected HTTP request");
        let req = timeout(remaining, HttpRequest::read(listener))
            .await
            .expect("request deadline");
        if req.first == expected {
            return req;
        }
        match req.first.as_str() {
            "GET /api/meta HTTP/1.1" => req.reply(200, json!({"version": "1.0.0"})).await,
            "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
            | "GET /api/storage/state/ui?authoritative=1 HTTP/1.1"
            | "GET /api/storage/config/server?authoritative=1 HTTP/1.1" => {
                req.reply(200, json!({})).await;
            }
            other => panic!("unexpected request while waiting for {expected}: {other}"),
        }
    }
}

async fn revalidate_prefs(prefs: &mut Preferences, listener: &TcpListener) {
    prefs.revalidate_transport();
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while prefs.is_transport_lost() {
        prefs.poll();
        if let Ok(req) = timeout(Duration::from_millis(40), HttpRequest::read(listener)).await {
            match req.first.as_str() {
                "GET /api/meta HTTP/1.1" => req.reply(200, json!({"version": "1.0.0"})).await,
                "GET /api/storage/config/ui?authoritative=1 HTTP/1.1"
                | "GET /api/storage/state/ui?authoritative=1 HTTP/1.1"
                | "GET /api/storage/config/server?authoritative=1 HTTP/1.1" => {
                    req.reply(200, json!({})).await;
                }
                other => panic!("unexpected revalidation request: {other}"),
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out revalidating transport"
        );
    }
}

#[test]
fn audit_prefs_uncertain_login_change_waits_for_successful_readback() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let backend = Backend::unauthenticated(&base).unwrap();
        let (done, ready) = bounded(1);
        let wake: rune::Waker = Arc::new(move || {
            let _ = done.try_send(());
        });
        let transport = Some((backend.client_id.clone(), 1));
        let (out, reply) = bounded(1);
        let mut state = State {
            authority: Some(backend.client_id.clone()),
            transport_epoch: Some(1),
            status: Some(LoginStartState::Off),
            pending_write_error: Some(LoginStartError::Failed),
            read_flight: Some((0, bounded(1).0, reply)),
            ..State::default()
        };
        out.try_send(Err("readback unavailable".into())).unwrap();
        state.poll_target(Some(&backend), transport.clone(), &wake);
        assert_eq!(state.failure, Some(Failure::Read));
        state.toggle_target(Some(&backend), true, Some(wake.clone()), true);
        assert!(
            state.write_flight.is_none(),
            "the previous Off value is unconfirmed"
        );
        state.reload_target(Some(&backend), true, Some(&wake));
        let retry = wait_for_request(&listener, "GET /api/opencode/login-start HTTP/1.1").await;
        retry.reply(200, json!({"state": "on"})).await;
        timeout(Duration::from_secs(3), ready.recv())
            .await
            .unwrap()
            .unwrap();
        state.poll_target(Some(&backend), transport, &wake);
        assert!(state.has_status_on());
        assert_eq!(state.failure, None);
        assert!(state.can_toggle(true));
        assert!(!state.can_toggle(false));
    });
}

#[test]
fn transport_drop_during_post_422_reload_unblocks_busy_and_reloads_on_reconnect() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
            .await
            .unwrap();
        let wake: rune::Waker = Arc::new(|| {});
        let mut prefs = Preferences::default();
        prefs.bind(Some(backend));
        prefs.show_opencode();

        let mut state = State::default();
        state.poll(&prefs, &wake);
        let initial_get =
            wait_for_request(&listener, "GET /api/opencode/login-start HTTP/1.1").await;
        initial_get.reply(200, json!({"state": "off"})).await;

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while state.status.is_none() {
            state.poll(&prefs, &wake);
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(state.status, Some(LoginStartState::Off));

        // Toggle triggers POST -> server refuses with 422 -> client starts post-422 reload GET.
        state.toggle(&prefs, Some(wake.clone()), true);
        let post_req = wait_for_request(&listener, "POST /api/opencode/login-start HTTP/1.1").await;
        post_req
            .reply(422, json!({"error": "login-start-unsupported-binary"}))
            .await;

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while state.read_flight.is_none() {
            state.poll(&prefs, &wake);
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(state.busy());
        assert!(state.pending_write_error.is_some());
        let _held_reload_get =
            wait_for_request(&listener, "GET /api/opencode/login-start HTTP/1.1").await;

        // Transport drops while the post-422 reload GET is in flight.
        prefs.mark_transport_lost();
        state.poll(&prefs, &wake);
        assert!(
            !state.busy(),
            "pending_write_error must not keep busy() true after transport drop"
        );
        assert!(state.pending_write_error.is_none());
        assert_eq!(state.failure, Some(Failure::UnsupportedBinary));
        assert!(prefs.can_retry());

        // While offline, toggle must remain inert even though can_retry() is true.
        state.toggle(&prefs, Some(wake.clone()), true);
        assert!(state.write_flight.is_none());

        // Reconnect must immediately dispatch an authoritative reload GET.
        revalidate_prefs(&mut prefs, &listener).await;
        state.poll(&prefs, &wake);
        assert!(state.read_flight.is_some());
        let reconnect_get =
            wait_for_request(&listener, "GET /api/opencode/login-start HTTP/1.1").await;
        reconnect_get.reply(200, json!({"state": "off"})).await;

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while state.read_flight.is_some() {
            state.poll(&prefs, &wake);
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(state.status, Some(LoginStartState::Off));
        assert_eq!(state.failure, None);
        assert!(!state.busy());
    });
}

#[test]
fn reconnect_during_inflight_post_schedules_followup_get_and_disables_switch_offline() {
    platform::block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let backend = Backend::connect(&format!("http://{}", listener.local_addr().unwrap()), "")
            .await
            .unwrap();
        let wake: rune::Waker = Arc::new(|| {});
        let mut prefs = Preferences::default();
        prefs.bind(Some(backend));
        prefs.show_opencode();

        let mut state = State::default();
        state.poll(&prefs, &wake);
        let initial_get =
            wait_for_request(&listener, "GET /api/opencode/login-start HTTP/1.1").await;
        initial_get.reply(200, json!({"state": "off"})).await;

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while state.status.is_none() {
            state.poll(&prefs, &wake);
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        // Start POST and hold its response across a drop + reconnect.
        state.toggle(&prefs, Some(wake.clone()), true);
        assert!(state.write_flight.is_some());
        let inflight_post =
            wait_for_request(&listener, "POST /api/opencode/login-start HTTP/1.1").await;

        // Drop transport while POST is in flight; then reconnect before POST finishes.
        prefs.mark_transport_lost();
        state.poll(&prefs, &wake);
        assert!(state.write_flight.is_some());
        assert!(state.needs_reload);

        revalidate_prefs(&mut prefs, &listener).await;
        state.poll(&prefs, &wake);
        assert!(
            state.read_flight.is_none(),
            "must wait for in-flight POST to settle before issuing follow-up GET"
        );

        // Late POST response arrives after reconnect: must be ignored and trigger a fresh GET.
        inflight_post.reply(200, json!({"state": "on"})).await;
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while state.write_flight.is_some() {
            state.poll(&prefs, &wake);
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(
            state.status,
            Some(LoginStartState::Off),
            "stale pre-reconnect POST reply must not be applied directly"
        );
        assert!(
            state.read_flight.is_some(),
            "settling a pre-reconnect POST must immediately schedule an authoritative GET"
        );

        let followup_get =
            wait_for_request(&listener, "GET /api/opencode/login-start HTTP/1.1").await;
        followup_get.reply(200, json!({"state": "on"})).await;

        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while state.read_flight.is_some() {
            state.poll(&prefs, &wake);
            assert!(std::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(state.status, Some(LoginStartState::On));
        assert!(!state.busy());
        assert!(!state.needs_reload);

        // Even when completely idle, dropping transport must disable the rendered switch
        // despite can_retry() staying true.
        prefs.mark_transport_lost();
        state.poll(&prefs, &wake);
        assert!(prefs.can_retry());
        struct Harness {
            status: super::super::Status,
            shared: Rc<RefCell<Preferences>>,
            wake: rune::Waker,
        }
        let shared = Rc::new(RefCell::new(prefs));
        let mut status = super::super::Status::default();
        status.login_start = state;
        let mut rt = rune::Runtime::new(
            Harness {
                status,
                shared,
                wake,
            },
            |h: &Harness, _| {
                let prefs = h.shared.borrow();
                h.status.login_start.view(
                    &prefs,
                    &h.shared,
                    Some(h.wake.clone()),
                    |h: &mut Harness| &mut h.status,
                )
            },
            (640.0, 240.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let (x, y) = rt.find("opencode-login-start-switch").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(
            rt.state.status.login_start.write_flight.is_none(),
            "login-start switch must stay disabled during transport outage"
        );
    });
}
