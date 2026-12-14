//! Native OS wake-lock coordination mirroring Solid's `wake-lock-eligibility.ts`.
use crate::State;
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
/// Solid parity (`shouldAppHoldWakeLock`):
/// hold wake lock when a local desktop window enables `keepComputerAwake` or any tab has active work.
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
pub(crate) fn is_local_window(s: &State) -> bool {
    if s.screen
        .launcher()
        .is_some_and(|launcher| launcher.local_connection())
    {
        return true;
    }
    crate::settings::bound_backend(s).is_some_and(|backend| is_loopback_url(backend.base.as_str()))
}

pub(crate) fn sync(s: &mut State) {
    #[cfg(target_arch = "wasm32")]
    {
        let _ = s;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let keep = crate::settings::keep_computer_awake(s);
        // A conversation waiting on a background shell is still working.
        let work = crate::workspace::has_wake_lock_eligible_work(s)
            || s.status_services.background_shells.keeps_awake();
        let local = is_local_window(s);
        let desired = should_hold(keep, work, local);
        s.wake_lock.apply(desired);
    }
}

pub(crate) fn release(s: &mut State) {
    s.wake_lock.release();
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

    fn agent_ui(running: bool, permission: bool, form: bool) -> AgentUi {
        let backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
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
                can_save: true,
                tool: None,
                diff: None,
            });
        }
        if form {
            ui.forms.push(Form {
                id: "form-1".into(),
                title: "Question".into(),
                fields: vec![],
                tool: None,
                infer_websearch: false,
                owner: Default::default(),
            });
        }
        ui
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
        sync(&mut s);
        assert!(s.wake_lock.desired());
        assert_eq!(s.wake_lock.transitions(), &[true]);

        // Coalesced: repeated sync does not re-emit transition.
        sync(&mut s);
        assert_eq!(s.wake_lock.transitions(), &[true]);

        // Switching to a remote server disables idle keepComputerAwake.
        crate::settings::fixture_config(
            &mut s,
            "https://remote.example.com:9898/",
            json!({"keepComputerAwake": true}),
        );
        sync(&mut s);
        assert!(!s.wake_lock.desired());
        assert_eq!(s.wake_lock.transitions(), &[true, false]);

        // Active streaming on the remote window still holds wake lock.
        s.phase = Phase::Streaming;
        sync(&mut s);
        assert!(s.wake_lock.desired());

        // Closing releases deterministically.
        release(&mut s);
        assert!(!s.wake_lock.desired());
        assert_eq!(s.wake_lock.transitions(), &[true, false, true, false]);
    }

    #[test]
    fn active_work_holds_wake_lock_until_permission_or_form_pauses_it() {
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.agent = Some(agent_ui(true, false, false));
        sync(&mut s);
        assert!(s.wake_lock.desired());

        // Pending permission pauses wake lock even while streaming.
        s.phase = Phase::Streaming;
        s.agent = Some(agent_ui(true, true, false));
        sync(&mut s);
        assert!(!s.wake_lock.desired());

        // Pending form also pauses wake lock.
        s.agent = Some(agent_ui(true, false, true));
        sync(&mut s);
        assert!(!s.wake_lock.desired());

        // Resuming work re-acquires wake lock.
        s.agent = Some(agent_ui(true, false, false));
        sync(&mut s);
        assert!(s.wake_lock.desired());

        // Offline agent with stale Phase::Streaming does not hold wake lock.
        let mut offline = agent_ui(true, false, false);
        offline.online = false;
        s.phase = Phase::Streaming;
        s.agent = Some(offline);
        sync(&mut s);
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
            sync(s);
            assert!(
                s.wake_lock.desired(),
                "inactive working tab must keep wake lock active"
            );
            // Switch back, pause with a pending permission, and switch away again.
            crate::workspace::select_index(s, 0, tx);
            s.agent = Some(agent_ui(true, true, false));
            crate::workspace::select_index(s, 1, tx);
            sync(s);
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
}
