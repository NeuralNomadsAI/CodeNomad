//! Native OS wake-lock coordination mirroring Solid's `wake-lock-eligibility.ts`.
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, Instant};

#[cfg(not(target_arch = "wasm32"))]
const KEEP_AWAKE_REASON: &str = "CodeNomad keeping system awake";

pub(crate) struct Controller {
    #[cfg(not(target_arch = "wasm32"))]
    desired: bool,
    #[cfg(not(target_arch = "wasm32"))]
    enabled: bool,
    #[cfg(not(target_arch = "wasm32"))]
    guard: Option<rune::KeepAwakeGuard>,
    #[cfg(not(target_arch = "wasm32"))]
    last_retry: Option<Instant>,
    #[cfg(all(test, not(target_arch = "wasm32")))]
    transitions: Vec<bool>,
    /// What the window was last asked: the display stays on during a voice call.
    call_display: bool,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            desired: false,
            #[cfg(not(target_arch = "wasm32"))]
            enabled: !cfg!(any(test, feature = "test-support"))
                && !rune_theme_codenomad::shell::is_headless()
                && rune::keep_awake_supported(rune::KeepAwakeScope::System),
            #[cfg(not(target_arch = "wasm32"))]
            guard: None,
            #[cfg(not(target_arch = "wasm32"))]
            last_retry: None,
            #[cfg(all(test, not(target_arch = "wasm32")))]
            transitions: Vec::new(),
            call_display: false,
        }
    }
}

impl Controller {
    #[cfg(not(target_arch = "wasm32"))]
    fn apply(&mut self, desired: bool) {
        self.apply_with(desired, || {
            rune::KeepAwakeGuard::acquire(rune::KeepAwakeScope::System, KEEP_AWAKE_REASON).ok()
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn apply_with(
        &mut self,
        desired: bool,
        acquire: impl FnOnce() -> Option<rune::KeepAwakeGuard>,
    ) {
        let changed = self.desired != desired;
        self.desired = desired;
        #[cfg(test)]
        if changed {
            self.transitions.push(desired);
        }
        if !desired {
            self.guard = None;
            self.last_retry = None;
        } else if self.enabled
            && self.guard.is_none()
            && self
                .last_retry
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(5))
        {
            // Retry once on the next sync, then throttle persistent refusals.
            self.guard = acquire();
            if !changed && self.guard.is_none() {
                self.last_retry = Some(Instant::now());
            }
        }
    }

    /// Keeps this window's display on while `on_call`. Android's `VoiceAudio.kt` does it there.
    pub(crate) fn sync_call_display(&mut self, on_call: bool, tx: &mut rune::Tx) {
        if let Some(on) = self.take_call_display_change(on_call)
            && cfg!(not(target_os = "android"))
        {
            tx.set_keep_awake(on);
        }
    }

    fn take_call_display_change(&mut self, on_call: bool) -> Option<bool> {
        (std::mem::replace(&mut self.call_display, on_call) != on_call).then_some(on_call)
    }

    // `call_display` stays: only a `Tx` can change the window's hold, which closing releases.
    fn release(&mut self) {
        #[cfg(not(target_arch = "wasm32"))]
        self.apply(false);
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn desired(&self) -> bool {
        self.desired
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn transitions(&self) -> &[bool] {
        &self.transitions
    }
}

#[cfg(not(target_arch = "wasm32"))]
/// Hold wake lock when a local desktop window enables `keepComputerAwake` or any local tab / local
/// background shell has active work.
pub(crate) fn should_hold(
    keep_computer_awake: bool,
    has_eligible_work: bool,
    local_window: bool,
) -> bool {
    (local_window && keep_computer_awake) || has_eligible_work
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_loopback_url(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, right)| right);
    if host_port.is_empty() {
        return false;
    }
    let host = if let Some(inner) = host_port.strip_prefix('[') {
        let Some((addr, _)) = inner.split_once(']') else {
            return false;
        };
        addr
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.parse::<std::net::IpAddr>()
        .is_ok_and(|ip| ip.is_loopback())
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_local_backend(backend: &codenomad_client::backend::Backend) -> bool {
    !backend.client.relayed() && is_loopback_url(&backend.base)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_local_window(
    local_launcher: bool,
    backend: Option<&codenomad_client::backend::Backend>,
) -> bool {
    local_launcher || backend.is_some_and(is_local_backend)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sync(
    controller: &mut Controller,
    keep_computer_awake: bool,
    has_eligible_work: bool,
    local_window: bool,
) {
    let desired = should_hold(keep_computer_awake, has_eligible_work, local_window);
    controller.apply(desired);
}

pub(crate) fn release(controller: &mut Controller) {
    controller.release();
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{
        Phase,
        agent::{self, Ui as AgentUi},
        agent_api::{Form, Permission},
        backend::Backend,
        workspace::Ui as WorkspaceUi,
    };
    use serde_json::json;

    fn agent_ui_with_backend(
        backend: Backend,
        running: bool,
        permission: bool,
        form: bool,
    ) -> AgentUi {
        let mut ui = AgentUi::new(agent::start(backend, std::sync::Arc::new(|| {})));
        ui.online = true;
        ui.running = running;
        if permission {
            ui.permissions.push(Permission {
                id: "perm-1".into(),
                session_id: String::new(),
                action: "bash".into(),
                resources: vec![],
                message: String::new(),
                supported: true,
                save: vec!["*".into()],
                can_save: true,
                tool: None,
                diff: None,
                detail: None,
                review_v2: false,
            });
        }
        if form {
            ui.forms.push(Form {
                id: "form-1".into(),
                title: "Question".into(),
                fields: vec![],
                tool: None,
                kind: None,
                infer_websearch: false,
                owner: Default::default(),
            });
        }
        ui
    }

    fn agent_ui(running: bool, permission: bool, form: bool) -> AgentUi {
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        agent_ui_with_backend(backend, running, permission, form)
    }

    fn relayed_ssh_backend() -> Backend {
        use codenomad_client::settings::servers::{RemoteServerProfile, SshConfig, open_profile};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        crate::platform::block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                        break;
                    }
                    head.push(byte[0]);
                }
                let header_text = String::from_utf8_lossy(&head);
                let content_len = header_text
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())
                            .flatten()
                    })
                    .unwrap_or(0);
                if content_len > 0 {
                    let mut body = vec![0u8; content_len];
                    let _ = socket.read_exact(&mut body).await;
                }
                let reply = concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: application/json\r\n",
                    "x-codenomad-backend-authority: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\r\n",
                    "Content-Length: 2\r\n",
                    "Connection: close\r\n\r\n",
                    "{}"
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
            let host = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            let profile = RemoteServerProfile {
                id: "ssh-prod".into(),
                name: "Prod SSH".into(),
                base_url: String::new(),
                skip_tls_verify: false,
                tls_pin: None,
                ssh: Some(SshConfig {
                    host: "prod.example.com".into(),
                }),
                extra: Default::default(),
            };
            let backend = open_profile(&host, &profile, None, None, None)
                .await
                .unwrap();
            server.await.unwrap();
            assert!(backend.client.relayed());
            assert!(is_loopback_url(&backend.base));
            backend
        })
    }

    #[test]
    fn call_display_changes_only_on_transitions() {
        let mut controller = Controller::default();
        let changes = [false, true, true, false, false]
            .map(|on_call| controller.take_call_display_change(on_call));
        assert_eq!(changes, [None, Some(true), None, Some(false), None]);
    }

    #[test]
    fn eligibility_matrix_matches_solid_contract() {
        assert!(!should_hold(false, false, true));
        assert!(should_hold(true, false, true));
        assert!(!should_hold(true, false, false));
        assert!(should_hold(false, true, false));
        assert!(should_hold(false, true, true));
        assert!(should_hold(true, true, true));
    }

    #[test]
    fn loopback_url_detection_accepts_only_loopback_hosts() {
        assert!(is_loopback_url("http://127.0.0.1:9898/"));
        assert!(is_loopback_url("http://127.0.1.1:3000/api"));
        assert!(is_loopback_url("http://localhost:3000/"));
        assert!(is_loopback_url("https://LOCALHOST/"));
        assert!(is_loopback_url("http://[::1]:9898/"));
        assert!(is_loopback_url("http://user:pass@127.0.0.1:9898/"));
        assert!(!is_loopback_url("https://example.com:9898/"));
        assert!(!is_loopback_url("http://192.168.1.10:9898/"));
        assert!(!is_loopback_url("http://localhost.evil.com/"));
        assert!(!is_loopback_url("not-a-url"));
    }

    #[test]
    fn sync_holds_for_local_keep_awake_and_ignores_remote_idle_preference() {
        let mut s = crate::init();
        crate::settings::fixture_config(
            &mut s,
            "http://127.0.0.1:9898/",
            json!({"keepComputerAwake": true}),
        );
        crate::sync_wake_lock(&mut s);
        assert!(s.wake_lock.desired());
        assert_eq!(s.wake_lock.transitions(), &[true]);

        // Coalesced: repeated sync does not re-emit transition.
        crate::sync_wake_lock(&mut s);
        assert_eq!(s.wake_lock.transitions(), &[true]);

        // Switching to a remote server disables idle keepComputerAwake.
        crate::settings::fixture_config(
            &mut s,
            "https://remote.example.com:9898/",
            json!({"keepComputerAwake": true}),
        );
        crate::sync_wake_lock(&mut s);
        assert!(!s.wake_lock.desired());
        assert_eq!(s.wake_lock.transitions(), &[true, false]);

        // Active streaming on the remote window must not hold wake lock.
        s.phase = Phase::Streaming;
        crate::sync_wake_lock(&mut s);
        assert!(!s.wake_lock.desired());

        // Active streaming on a local server holds wake lock even when keepComputerAwake is false.
        crate::settings::fixture_config(
            &mut s,
            "http://127.0.0.1:9898/",
            json!({"keepComputerAwake": false}),
        );
        crate::sync_wake_lock(&mut s);
        assert!(s.wake_lock.desired());

        // Closing releases deterministically.
        release(&mut s.wake_lock);
        assert!(!s.wake_lock.desired());
        assert_eq!(s.wake_lock.transitions(), &[true, false, true, false]);
    }

    #[test]
    fn active_work_holds_wake_lock_until_permission_or_form_pauses_it() {
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.agent = Some(agent_ui(true, false, false));
        crate::sync_wake_lock(&mut s);
        assert!(s.wake_lock.desired());

        // Pending permission pauses wake lock even while streaming.
        s.phase = Phase::Streaming;
        s.agent = Some(agent_ui(true, true, false));
        crate::sync_wake_lock(&mut s);
        assert!(!s.wake_lock.desired());

        // Pending form also pauses wake lock.
        s.agent = Some(agent_ui(true, false, true));
        crate::sync_wake_lock(&mut s);
        assert!(!s.wake_lock.desired());

        // Resuming work re-acquires wake lock.
        s.agent = Some(agent_ui(true, false, false));
        crate::sync_wake_lock(&mut s);
        assert!(s.wake_lock.desired());

        // Offline agent with stale Phase::Streaming does not hold wake lock.
        let mut offline = agent_ui(true, false, false);
        offline.online = false;
        s.phase = Phase::Streaming;
        s.agent = Some(offline);
        crate::sync_wake_lock(&mut s);
        assert!(!s.wake_lock.desired());
    }

    #[test]
    fn background_cached_tab_with_active_work_holds_wake_lock() {
        let mut s = crate::init();
        let mut ui = WorkspaceUi::new();
        ui.fixture_hydrate(crate::workspace::Snapshot {
            revision: 1,
            saved_at: 0,
            panel_widths: [None, None],
            file_wrap: None,
            tabs: vec![
                crate::workspace::Tab::Workspace(crate::workspace::Workspace {
                    backend_id: None,
                    server_id: None,
                    folder: "D:/repo".into(),
                    project_name: None,
                    temporary: false,
                    occurrence: 1,
                    workspace_id: Some("ws-1".into()),
                    active_session_id: Some("ses-1".into()),
                    drafts: Default::default(),
                    attachment_drafts: Default::default(),
                    attachment_parts: Default::default(),
                    view: Default::default(),
                }),
                crate::workspace::Tab::Blank,
            ],
            active: Some(0),
        });
        ui.fixture_ready();
        s.workspace = Some(ui);
        s.phase = Phase::Streaming;
        s.agent = Some(agent_ui(true, false, false));
        let mut rt = rune::Runtime::new(
            s,
            |_, _| rune::el(),
            (800.0, 600.0),
            rune::Env::new(false, 1.0),
        );
        rt.update(|s, tx| {
            // Switching to tab 1 stashes the working tab 0 into its cache.
            crate::workspace::select_index(s, 1, tx);
            assert_eq!(s.workspace.as_ref().unwrap().active_index(), 1);
            assert!(s.agent.is_none());
            crate::sync_wake_lock(s);
            assert!(
                s.wake_lock.desired(),
                "inactive working tab must keep wake lock active"
            );
            // Switch back, pause with a pending permission, and switch away again.
            crate::workspace::select_index(s, 0, tx);
            s.agent = Some(agent_ui(true, true, false));
            crate::workspace::select_index(s, 1, tx);
            crate::sync_wake_lock(s);
            assert!(
                !s.wake_lock.desired(),
                "inactive tab blocked on permission must not hold wake lock"
            );
        });
    }

    #[test]
    fn persistent_refusal_allows_a_retry_without_acquiring_every_frame() {
        let mut controller = Controller {
            enabled: true,
            ..Default::default()
        };
        let mut attempts = 0;
        for _ in 0..100 {
            controller.apply_with(true, || {
                attempts += 1;
                None
            });
        }
        assert_eq!(attempts, 2);
        assert_eq!(controller.transitions(), &[true]);
        controller.release();
        controller.apply_with(true, || {
            attempts += 1;
            None
        });
        assert_eq!(attempts, 3);
    }

    #[test]
    fn controller_acquires_system_scope_guard_and_releases_cleanly() {
        let mut controller = Controller {
            enabled: rune::keep_awake_supported(rune::KeepAwakeScope::System),
            ..Default::default()
        };

        controller.apply(false);
        assert!(controller.guard.is_none());
        assert!(controller.transitions().is_empty());

        controller.apply(true);
        assert!(controller.desired());
        if controller.enabled {
            let guard = controller
                .guard
                .as_ref()
                .expect("supported desktop target acquires a System keep-awake guard");
            assert_eq!(guard.scope(), rune::KeepAwakeScope::System);
            assert!(guard.is_active());
        } else {
            assert!(controller.guard.is_none());
        }

        // Coalesced: repeated true does not re-acquire or emit another transition.
        controller.apply(true);
        assert_eq!(controller.transitions(), &[true]);

        controller.apply(false);
        assert!(!controller.desired());
        assert!(controller.guard.is_none());

        controller.apply(true);
        if controller.enabled {
            assert!(controller.guard.is_some());
        }
        controller.release();
        assert!(!controller.desired());
        assert!(controller.guard.is_none());
        assert_eq!(controller.transitions(), &[true, false, true, false]);
    }

    #[test]
    fn remote_and_relayed_tabs_do_not_hold_wake_lock_while_local_tabs_do() {
        let relayed = relayed_ssh_backend();
        assert!(!is_local_backend(&relayed));
        assert!(is_local_backend(
            &Backend::unauthenticated("http://127.0.0.1:9898/").unwrap()
        ));
        assert!(is_local_backend(
            &Backend::unauthenticated("http://localhost:3000/").unwrap()
        ));
        assert!(is_local_backend(
            &Backend::unauthenticated("http://[::1]:9898/").unwrap()
        ));
        assert!(!is_local_backend(
            &Backend::unauthenticated("https://remote.example.com:9898/").unwrap()
        ));

        for local_url in [
            "http://127.0.0.1:9/",
            "http://localhost:3000/",
            "http://[::1]:9898/",
        ] {
            let mut s = crate::init();
            s.phase = Phase::Streaming;
            s.agent = Some(agent_ui_with_backend(
                Backend::unauthenticated(local_url).unwrap(),
                true,
                false,
                false,
            ));
            crate::sync_wake_lock(&mut s);
            assert!(
                s.wake_lock.desired(),
                "local active tab ({local_url}) must hold wake lock"
            );
        }

        // Direct remote active tab must not hold wake lock even while streaming on a local desktop window.
        let mut s = crate::init();
        crate::settings::fixture_config(
            &mut s,
            "http://127.0.0.1:9898/",
            json!({"keepComputerAwake": false}),
        );
        s.phase = Phase::Streaming;
        s.agent = Some(agent_ui_with_backend(
            Backend::unauthenticated("https://remote.example.com:9898/").unwrap(),
            true,
            false,
            false,
        ));
        crate::sync_wake_lock(&mut s);
        assert!(!s.wake_lock.desired());

        // Managed SSH (relayed) active tab must not hold wake lock despite its loopback relay URL.
        s.agent = Some(agent_ui_with_backend(relayed.clone(), true, false, false));
        crate::sync_wake_lock(&mut s);
        assert!(!s.wake_lock.desired());

        // Cached background tabs: remote and relayed working tabs must not hold wake lock.
        for (label, backend) in [
            (
                "remote",
                Backend::unauthenticated("https://remote.example.com:9898/").unwrap(),
            ),
            ("relayed SSH", relayed),
        ] {
            let mut s = crate::init();
            crate::settings::fixture_config(
                &mut s,
                "http://127.0.0.1:9898/",
                json!({"keepComputerAwake": false}),
            );
            let mut ui = WorkspaceUi::new();
            ui.fixture_hydrate(crate::workspace::Snapshot {
                revision: 1,
                saved_at: 0,
                panel_widths: [None, None],
                file_wrap: None,
                tabs: vec![
                    crate::workspace::Tab::Workspace(crate::workspace::Workspace {
                        backend_id: Some("ssh-prod".into()),
                        server_id: Some("srv-remote".into()),
                        folder: "/remote/repo".into(),
                        project_name: None,
                        temporary: false,
                        occurrence: 1,
                        workspace_id: Some("ws-r".into()),
                        active_session_id: Some("ses-r".into()),
                        drafts: Default::default(),
                        attachment_drafts: Default::default(),
                        attachment_parts: Default::default(),
                        view: Default::default(),
                    }),
                    crate::workspace::Tab::Blank,
                ],
                active: Some(0),
            });
            ui.fixture_ready();
            s.workspace = Some(ui);
            s.phase = Phase::Streaming;
            s.agent = Some(agent_ui_with_backend(backend, true, false, false));
            let mut rt = rune::Runtime::new(
                s,
                |_, _| rune::el(),
                (800.0, 600.0),
                rune::Env::new(false, 1.0),
            );
            rt.update(|s, tx| {
                crate::workspace::select_index(s, 1, tx);
                crate::sync_wake_lock(s);
                assert!(
                    !s.wake_lock.desired(),
                    "cached {label} tab must not hold wake lock"
                );
            });
        }
    }

    #[test]
    fn background_shells_keep_awake_only_for_local_backends() {
        let relayed = relayed_ssh_backend();

        for local_url in [
            "http://127.0.0.1:9898/",
            "http://localhost:3000/",
            "http://[::1]:9898/",
        ] {
            let mut s = crate::init();
            s.status_services
                .background_shells
                .fixture_running_for_wake_lock(Backend::unauthenticated(local_url).unwrap());
            assert!(s.status_services.background_shells.keeps_awake());
            crate::sync_wake_lock(&mut s);
            assert!(
                s.wake_lock.desired(),
                "local background shell ({local_url}) must hold wake lock"
            );
        }

        for (label, backend) in [
            (
                "remote",
                Backend::unauthenticated("https://remote.example.com:9898/").unwrap(),
            ),
            ("relayed SSH", relayed),
        ] {
            let mut s = crate::init();
            crate::settings::fixture_config(
                &mut s,
                "http://127.0.0.1:9898/",
                json!({"keepComputerAwake": false}),
            );
            s.status_services
                .background_shells
                .fixture_running_for_wake_lock(backend);
            assert!(
                !s.status_services.background_shells.keeps_awake(),
                "{label} background shell must not keep local computer awake"
            );
            crate::sync_wake_lock(&mut s);
            assert!(!s.wake_lock.desired());
        }
    }
}
