//! The shown, locally bound conversation owns one browser attachment hold.
use std::time::Duration;

use codenomad_client::{
    Receiver, Sender, bounded,
    http::{is_loopback_http_url, random_uuid_v4},
    native_browser::{
        answer_native_browser_request, hold_native_browser, next_native_browser_request,
        release_native_browser,
    },
};

use crate::{State, backend::Backend, platform};

const RENEW: Duration = Duration::from_secs(15);
const SERVE_RETRY_BASE: Duration = Duration::from_millis(500);
const SERVE_RETRY_MAX: Duration = Duration::from_secs(32);

fn hold_retry_delay(renew: Duration, consecutive_errors: u32) -> Duration {
    let factor = 1u32 << consecutive_errors.saturating_sub(1).min(2);
    renew.saturating_mul(factor)
}

fn serve_retry_delay(consecutive_errors: u32) -> Duration {
    SERVE_RETRY_BASE
        .saturating_mul(1u32 << consecutive_errors.min(6))
        .min(SERVE_RETRY_MAX)
}

#[derive(Default)]
pub(crate) struct ViewHold(Option<Active>);

struct Active {
    backend: Backend,
    stop: Sender<()>,
    done: Receiver<()>,
}

fn same_target(a: &Backend, b: &Backend) -> bool {
    a.base == b.base
        && a.workspace == b.workspace
        && a.session == b.session
        && a.client.same_connection(&b.client)
}

impl ViewHold {
    pub(super) fn sync(&mut self, desired: Option<Backend>) {
        if self
            .0
            .as_ref()
            .zip(desired.as_ref())
            .is_some_and(|(active, desired)| same_target(&active.backend, desired))
        {
            return;
        }
        self.0.take();
        if let Some(backend) = desired
            && let Ok(id) = random_uuid_v4()
        {
            let (stop, stopped) = bounded(1);
            let (completed, done) = bounded(1);
            let connection = backend.clone();
            platform::spawn(async move {
                let channel = (!cfg!(test)).then(|| {
                    let (connection, id, stopped) =
                        (connection.clone(), id.clone(), stopped.clone());
                    tokio::spawn(async move { serve(&connection, &id, stopped).await })
                });
                maintain(&connection, &id, stopped, RENEW).await;
                if let Some(channel) = channel {
                    channel.abort();
                }
                let _ = completed.try_send(());
            });
            self.0 = Some(Active {
                backend,
                stop,
                done,
            });
        }
    }

    pub(crate) fn close(&mut self) {
        if let Some(Active { stop, done, .. }) = self.0.take() {
            stop.close();
            // Give the release a turn before the owning process shuts down its backend.
            platform::block_on(async {
                let _ = tokio::time::timeout(Duration::from_millis(500), done.recv()).await;
            });
        }
    }
}

async fn serve(backend: &Backend, id: &str, stopped: Receiver<()>) {
    let mut consecutive_errors: u32 = 0;
    while !stopped.is_closed() {
        match next_native_browser_request(backend, id).await {
            Ok(Some(command)) if !stopped.is_closed() => {
                consecutive_errors = 0;
                if let Some(request) = command["id"].as_str() {
                    let result =
                        super::native_browser_bridge::from_relay(&command, stopped.clone()).await;
                    if !stopped.is_closed() {
                        let _ = answer_native_browser_request(backend, id, request, result).await;
                    }
                }
            }
            Ok(_) => {
                consecutive_errors = 0;
            }
            Err(_) => {
                let delay = serve_retry_delay(consecutive_errors);
                consecutive_errors = consecutive_errors.saturating_add(1);
                if tokio::time::timeout(delay, stopped.recv()).await.is_ok() {
                    break;
                }
            }
        }
    }
}

async fn maintain(backend: &Backend, id: &str, stopped: Receiver<()>, renew: Duration) {
    if stopped.is_closed() {
        return;
    }
    let mut consecutive_errors: u32 = 0;
    loop {
        if hold_native_browser(backend, id).await.is_ok() {
            consecutive_errors = 0;
        } else {
            consecutive_errors = consecutive_errors.saturating_add(1);
        }
        let next = tokio::time::Instant::now() + hold_retry_delay(renew, consecutive_errors);
        // Finish a sent PUT before DELETE so a slow renewal cannot resurrect a retired view.
        if stopped.is_closed() || tokio::time::timeout_at(next, stopped.recv()).await.is_ok() {
            let _ = release_native_browser(backend, id).await;
            return;
        }
    }
}

pub(crate) fn target(s: &State) -> Option<Backend> {
    if s.screen.is_launcher()
        || s.stream_offline
        || s.phase.reconnecting()
        || s.phase == crate::Phase::Failed
        || crate::chat::reader::placement_pending(s)
    {
        return None;
    }
    let launcher = s.screen.launcher()?;
    let project = launcher.project.as_ref()?;
    let backend = launcher.connection.as_ref()?;
    let (_, saved) = crate::workspace::active_workspace(s)?;
    let session = saved
        .active_session_id
        .as_ref()
        .filter(|id| !id.is_empty())?;
    let bound = s.composer.picker.backend()?;
    // A local project, or a saved server's reached through the local host's relay.
    let local = launcher.local_connection() && saved.backend_id.is_none();
    if !(local || backend.client.relayed())
        || launcher.authentication_required
        || !is_loopback_http_url(&backend.base)
        || !bound.client.same_connection(&backend.client)
        || bound.base != backend.base
        || bound.workspace != project.id
        || bound.session != *session
    {
        return None;
    }
    Some(bound.clone())
}

pub(crate) fn sync(s: &mut State) {
    // A floating session holds through its window only: one hold per session, one target.
    let desired = target(s).filter(|backend| !super::detached::is_detached(s, &backend.session));
    s.preview.native_browser_hold.sync(desired);
    super::detached::sync_hold(s);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
        net::TcpListener,
    };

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
    fn view_acquires_locally_and_releases_when_offline_switching_sessions_or_leaving() {
        platform::block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let mut s = shown(&format!("http://{}/", listener.local_addr().unwrap()));
            let mut first = target(&s).unwrap();
            let mut hold = ViewHold::default();
            hold.sync(Some(first.clone()));
            let (put, body) = request(&listener).await;
            assert_eq!(body["sessionId"], "ses_first");
            let old = put.strip_prefix("PUT ").unwrap();
            s.stream_offline = true;
            hold.sync(target(&s));
            assert_eq!(request(&listener).await.0, format!("DELETE {old}"));

            s.stream_offline = false;
            hold.sync(target(&s));
            let (put, _) = request(&listener).await;
            first.session = "ses_second".into();
            crate::workspace::bound(&mut s, &first);
            s.composer.picker.bind(first);
            hold.sync(target(&s));
            let (a, b) = (request(&listener).await, request(&listener).await);
            assert!([&a.0, &b.0].contains(&&put.replacen("PUT ", "DELETE ", 1)));
            assert_eq!(
                if a.0.starts_with("PUT ") { a.1 } else { b.1 }["sessionId"],
                "ses_second"
            );

            s.screen.launcher_mut().unwrap().connection =
                Some(Backend::unauthenticated("https://remote.invalid/").unwrap());
            hold.sync(target(&s));
            assert!(request(&listener).await.0.starts_with("DELETE "));
            s.screen.show_launcher();
            assert!(target(&s).is_none());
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
                ssh: None,
                extra: Default::default(),
            };
            let host = Backend::unauthenticated(&host_base).unwrap();
            let admitted = profile.clone();
            let admission =
                tokio::spawn(async move { admit_profile(&host, &admitted).await.unwrap() });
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
            launcher.saved_server =
                Some(crate::launcher::saved_server::Selection::fixture_connected(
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
            hold.sync(target(&s));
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
            let id = random_uuid_v4().unwrap();
            let task = tokio::spawn(async move {
                maintain(&backend, &id, rx, Duration::from_millis(50)).await
            });
            let put = request(&listener).await;
            assert_eq!(request(&listener).await, put);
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
        // The main window's hold leaves the floating session to its window.
        sync(&mut rt.state);
        assert!(rt.state.preview.native_browser_hold.0.is_none());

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
        let mut hold = ViewHold::default();
        hold.sync(target(&shown(&base)));
        let (put, _) = platform::block_on(request(&listener));
        let (tx, rx) = bounded(1);
        platform::spawn(async move {
            let _ = tx.send(request(&listener).await).await;
        });
        hold.close();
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
            let task = tokio::spawn(async move { serve(&serve_backend, &serve_id, rx).await });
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
}
