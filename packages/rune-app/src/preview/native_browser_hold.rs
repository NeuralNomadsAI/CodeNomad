//! Browser leases for connected project tabs, including their background conversations.
use std::future::Future;
use std::task::Poll;
use std::time::{Duration, Instant};
use tokio::sync::watch;

use codenomad_client::{
    Receiver, Sender, bounded,
    http::{is_loopback_http_url, random_uuid_v4},
    native_browser::{
        answer_native_browser_request, hold_native_browser, next_native_browser_request,
        release_native_browser,
    },
};

use super::native_browser_bridge::Delivery;
use crate::{State, backend::Backend, platform};

const RENEW: Duration = Duration::from_secs(15);
const RECENT_ACTIVITY: Duration = Duration::from_secs(60);
const SERVE_RETRY_BASE: Duration = Duration::from_millis(500);
const SERVE_RETRY_MAX: Duration = Duration::from_secs(32);
// Match the backend's native_browser::MAX_SESSIONS attachment budget.
const SESSION_LIMIT: usize = 16;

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
    // (idle, owns preview)
    status: watch::Sender<(bool, bool)>,
    recent_until: Option<Instant>,
    stop: Sender<()>,
    done: Receiver<()>,
}

pub(super) fn same_target(a: &Backend, b: &Backend) -> bool {
    a.base == b.base
        && a.workspace == b.workspace
        && a.session == b.session
        && a.client.same_connection(&b.client)
}

impl ViewHold {
    fn sync(&mut self, desired: Option<Backend>, delivery: Option<Delivery>, status: (bool, bool)) {
        if let Some((active, _)) = self
            .0
            .as_ref()
            .zip(desired.as_ref())
            .filter(|(active, desired)| same_target(&active.backend, desired))
        {
            active.status.send_if_modified(|previous| {
                if *previous == status {
                    return false;
                }
                *previous = status;
                true
            });
            return;
        }
        self.0.take();
        if let Some(backend) = desired
            && let Ok(id) = random_uuid_v4()
        {
            let (stop, stopped) = bounded(1);
            let (completed, done) = bounded(1);
            let (status, current) = watch::channel(status);
            let connection = backend.clone();
            platform::spawn(async move {
                let channel = delivery.map(|delivery| {
                    let (connection, id, stopped) =
                        (connection.clone(), id.clone(), stopped.clone());
                    tokio::spawn(
                        async move { serve(&connection, &id, stopped, Some(delivery)).await },
                    )
                });
                maintain(&connection, &id, stopped, RENEW, current).await;
                if let Some(channel) = channel {
                    channel.abort();
                }
                let _ = completed.try_send(());
            });
            self.0 = Some(Active {
                backend,
                status,
                recent_until: None,
                stop,
                done,
            });
        }
    }
}

async fn serve(backend: &Backend, id: &str, stopped: Receiver<()>, delivery: Option<Delivery>) {
    let mut consecutive_errors: u32 = 0;
    while !stopped.is_closed() {
        match next_native_browser_request(backend, id).await {
            Ok(Some(command)) if !stopped.is_closed() => {
                consecutive_errors = 0;
                if let (Some(request), Some(delivery)) = (command["id"].as_str(), &delivery) {
                    let result = delivery
                        .from_relay(backend, &command, stopped.clone())
                        .await;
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

async fn maintain(
    backend: &Backend,
    id: &str,
    stopped: Receiver<()>,
    renew: Duration,
    mut status: watch::Receiver<(bool, bool)>,
) {
    if stopped.is_closed() {
        return;
    }
    let mut consecutive_errors: u32 = 0;
    loop {
        let (idle, has_preview) = *status.borrow_and_update();
        if hold_native_browser(backend, id, idle, has_preview)
            .await
            .is_ok()
        {
            consecutive_errors = 0;
        } else {
            consecutive_errors = consecutive_errors.saturating_add(1);
        }
        let next = tokio::time::Instant::now() + hold_retry_delay(renew, consecutive_errors);
        // Finish a sent PUT before DELETE so a slow renewal cannot resurrect a retired view.
        // Polled in this order (stop, status, timer); rune-app's tokio has no `macros` feature.
        let mut stop = std::pin::pin!(stopped.recv());
        let mut changed = std::pin::pin!(status.changed());
        let mut sleep = std::pin::pin!(tokio::time::sleep_until(next));
        let release = std::future::poll_fn(|cx| {
            if stop.as_mut().poll(cx).is_ready() {
                return Poll::Ready(true);
            }
            if let Poll::Ready(changed) = changed.as_mut().poll(cx) {
                return Poll::Ready(changed.is_err());
            }
            sleep.as_mut().poll(cx).map(|()| false)
        })
        .await;
        if release {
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
        || backend.client.pinned_transport()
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

#[derive(Default)]
pub(crate) struct SessionHolds(Vec<(String, ViewHold)>);

impl SessionHolds {
    pub(crate) fn close(&mut self) {
        let holds = std::mem::take(&mut self.0);
        for (_, hold) in &holds {
            if let Some(active) = &hold.0 {
                active.stop.close();
            }
        }
        // Give every release a turn before the owning process shuts down its backend.
        platform::block_on(async {
            let _ = tokio::time::timeout(Duration::from_millis(500), async {
                for (_, mut hold) in holds {
                    if let Some(active) = hold.0.take() {
                        let _ = active.done.recv().await;
                    }
                }
            })
            .await;
        });
    }

    pub(super) fn forget_session(&mut self, session: &str, backend: Option<&Backend>) {
        self.0.retain(|(_, hold)| {
            hold.0.as_ref().is_some_and(|active| {
                active.backend.session != session
                    || backend.is_some_and(|source| {
                        source.base != active.backend.base
                            || !source.client.same_connection(&active.backend.client)
                    })
            })
        });
    }

    pub(super) fn note_activity(&mut self, backend: &Backend, tx: &mut rune::Tx) {
        if let Some(active) = self
            .0
            .iter_mut()
            .filter_map(|(_, hold)| hold.0.as_mut())
            .find(|hold| same_target(&hold.backend, backend))
        {
            active.recent_until = Some(Instant::now() + RECENT_ACTIVITY);
            tx.wake_after(RECENT_ACTIVITY);
        }
    }

    pub(super) fn has_recent_activity(&self, session: &str) -> bool {
        let now = Instant::now();
        self.0.iter().any(|(_, hold)| {
            hold.0.as_ref().is_some_and(|active| {
                active.backend.session == session
                    && active.recent_until.is_some_and(|until| until > now)
            })
        })
    }

    #[cfg(test)]
    pub(super) fn set_recent_activity_for_test(&mut self, session: &str, until: Option<Instant>) {
        if let Some(active) = self
            .0
            .iter_mut()
            .filter_map(|(_, hold)| hold.0.as_mut())
            .find(|active| active.backend.session == session)
        {
            active.recent_until = until;
            return;
        }
        let Some(until) = until else {
            return;
        };
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.session = session.to_owned();
        let (stop, _) = bounded(1);
        let (_, done) = bounded(1);
        let (status, _) = watch::channel((false, true));
        self.0.push((
            "direct".to_owned(),
            ViewHold(Some(Active {
                backend,
                status,
                recent_until: Some(until),
                stop,
                done,
            })),
        ));
    }

    #[cfg(test)]
    pub(super) fn seed_passive_hold_for_test(&mut self, tab: &str, backend: Backend) {
        let (stop, _) = bounded(1);
        let (_, done) = bounded(1);
        let (status, _) = watch::channel((false, false));
        self.0.push((
            tab.to_owned(),
            ViewHold(Some(Active {
                backend,
                status,
                recent_until: None,
                stop,
                done,
            })),
        ));
    }
}

fn scoped_backend(project: &Backend, session: &str) -> Backend {
    Backend {
        session: session.to_owned(),
        ..project.clone()
    }
}

/// Recheck the live occurrence, including between hold reconciliation and command dispatch.
pub(super) fn docked_target(
    s: &State,
    session: &str,
    accepts: impl Fn(&Backend) -> bool,
) -> Option<(Backend, String)> {
    if super::detached::is_detached(s, session)
        || (super::active_session_id(s).as_deref() == Some(session)
            && crate::chat::reader::placement_pending(s))
    {
        return None;
    }
    let owner = s.preview.owners.get(session);
    if owner.is_some_and(|owner| owner.window != super::MAIN_WINDOW_ID) {
        return None;
    }
    for (tab, hold) in &s.preview.native_browser_hold.0 {
        let Some(active) = &hold.0 else { continue };
        if active.backend.session != session || !accepts(&active.backend) {
            continue;
        }
        let chosen = owner.map_or(tab.as_str(), |owner| owner.instance_id.as_str());
        if crate::workspace::browser_projects(s).any(|(key, backend)| {
            key == chosen && same_target(&scoped_backend(&backend, session), &active.backend)
        }) {
            return Some((active.backend.clone(), chosen.to_owned()));
        }
    }
    None
}

pub(crate) fn sync(s: &mut State) {
    super::detached::sync_authority(s);
    let delivery = s
        .preview
        .native_browser_bridge
        .as_ref()
        .map(|bridge| bridge.delivery());
    if delivery.is_none() && !cfg!(test) {
        return;
    }
    let mut previous = std::mem::take(&mut s.preview.native_browser_hold.0);
    let mut desired: Vec<(String, Backend, bool)> = Vec::new();
    let floating = super::detached::hold_target(s);
    let mut admit = |tab: &str, backend: Backend, idle: bool| {
        if let Some(detached) = s
            .preview
            .detached
            .as_ref()
            .filter(|d| d.session_id == backend.session)
            && (detached.tab_key != tab
                || floating
                    .as_ref()
                    .is_none_or(|bound| !same_target(bound, &backend)))
        {
            return;
        }
        if !backend.session.is_empty()
            && !desired.iter().any(|(_, b, _)| same_target(b, &backend))
            && desired
                .iter()
                .filter(|(_, b, _)| b.base == backend.base)
                .take(SESSION_LIMIT)
                .count()
                < SESSION_LIMIT
        {
            desired.push((tab.to_owned(), backend, idle));
        }
    };
    if let Some(backend) = &floating
        && let Some(detached) = &s.preview.detached
        && super::native_browser_views::retains_target(s, &backend.session)
    {
        admit(&detached.tab_key, backend.clone(), false);
    }
    let projects: Vec<_> = crate::workspace::browser_projects(s).collect();
    for (tab, project) in &projects {
        let mut sessions: Vec<_> = crate::workspace::browser_sessions(s, tab).collect();
        sessions.sort_unstable();
        sessions.dedup();
        for session in sessions {
            admit(tab, scoped_backend(project, session), false);
        }
    }
    for (tab, project) in &projects {
        let mut sessions: Vec<_> = s.preview.owners.sessions_in(tab).collect();
        sessions.sort_unstable();
        for session in sessions {
            if super::native_browser_views::retains_target(s, session) {
                admit(tab, scoped_backend(project, session), false);
            }
        }
    }
    let now = Instant::now();
    for (tab, hold) in &previous {
        let Some(active) = &hold.0 else { continue };
        let b = &active.backend;
        if active.recent_until.is_some_and(|until| until > now)
            && projects.iter().any(|(key, project)| {
                *key == tab && same_target(&scoped_backend(project, &b.session), b)
            })
        {
            admit(tab, b.clone(), false);
        }
    }
    if let Some(backend) = target(s) {
        admit(&super::active_tab_key(s), backend, true);
    }
    let mut next: Vec<(String, ViewHold)> = Vec::new();
    for (tab, backend, idle) in desired {
        let mut hold = previous
            .iter_mut()
            .find(|(_, hold)| {
                hold.0
                    .as_ref()
                    .is_some_and(|active| same_target(&active.backend, &backend))
            })
            .map_or_else(ViewHold::default, |(_, hold)| std::mem::take(hold));
        let has_preview = super::native_browser_views::retains_target(s, &backend.session)
            && s.preview.owners.get(&backend.session).is_some_and(|owner| {
                owner.instance_id == tab
                    || projects.iter().any(|(key, project)| {
                        *key == owner.instance_id
                            && same_target(&scoped_backend(project, &backend.session), &backend)
                    })
            });
        hold.sync(Some(backend), delivery.clone(), (idle, has_preview));
        next.push((tab, hold));
    }
    s.preview.native_browser_hold.0 = next;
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
                .and_then(super::super::PlatformHost::unavailable_key)
                .is_some()
        );
        sync(&mut s);
        let (_, hold) = s.preview.native_browser_hold.0.first().unwrap();
        assert_eq!(*hold.0.as_ref().unwrap().status.borrow(), (true, false));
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
                maintain(&backend, &id, rx, Duration::from_millis(50), status).await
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
            let task =
                tokio::spawn(async move { serve(&serve_backend, &serve_id, rx, None).await });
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
