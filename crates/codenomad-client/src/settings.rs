//! Host-owned configuration and appearance, independent of any project location.
pub mod config_files;
pub mod images;
pub mod info;
pub mod integrations;
pub mod memory;
pub mod missions;
mod opencode_actions;
pub mod provider_auth;
mod providers;
pub mod remote;
pub mod server_admin;
pub mod servers;
pub mod speech;
pub mod stats;
pub mod websearch;
use crate::{
    Wake,
    backend::{Backend, read_json},
    history::Result,
    recovery::Input,
    runtime, stream,
};
pub use opencode_actions::{
    BinaryValidation, InstallError, LoginStartError, LoginStartState, OpenCodeLogs,
    install_opencode, install_opencode_checked, local_opencode_offer, opencode_local,
    opencode_login_start, opencode_logs, opencode_offer, set_opencode_login_start,
    validate_opencode_binary,
};
pub use providers::{Provider, providers};
pub(crate) use providers::{mission_catalog_change, provider_change};
use serde_json::Value;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU16, Ordering::SeqCst},
    },
    time::Duration,
};

async fn session_directory(backend: &Backend, workspace: &str, session: &str) -> Result<String> {
    if !crate::history::valid_id(workspace) || !crate::history::valid_id(session) {
        return Err("Invalid session Location".into());
    }
    let url = format!(
        "{}workspaces/{workspace}/instance/api/session/{session}",
        backend.base
    );
    let value = read_json(backend.client.get(url).send().await?.error_for_status()?).await?;
    let record = &value["data"];
    let location = &record["location"];
    if record["id"] != session || location.get("workspaceID").is_some() {
        return Err("Invalid session Location".into());
    }
    location["directory"]
        .as_str()
        .filter(|path| crate::absolute_server_path(path))
        .map(str::to_owned)
        .ok_or_else(|| "Invalid session directory".into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    Config,
    State,
    Server,
}
#[derive(Debug)]
pub enum PatchOutcome {
    Applied(Value),
    Rejected,
    Uncertain,
}

impl Owner {
    pub(crate) fn index(self) -> usize {
        match self {
            Self::Config => 0,
            Self::State => 1,
            Self::Server => 2,
        }
    }

    fn url(self, backend: &Backend) -> String {
        let path = match self {
            Self::Config => "api/storage/config/ui",
            Self::State => "api/storage/state/ui",
            Self::Server => "api/storage/config/server",
        };
        format!("{}{path}", backend.base)
    }

    pub async fn read(self, backend: &Backend) -> Result<Value> {
        self.read_document(self.read_response(backend).await?).await
    }

    async fn read_document(self, response: reqwest::Response) -> Result<Value> {
        let value = match self {
            // Match the Missions reader: saved briefs can exceed 2 MiB in UTF-8.
            Self::Config => crate::backend::read_json_limited(response, 4 * 1024 * 1024).await?,
            Self::State | Self::Server => read_json(response).await?,
        };
        self.validate(value)
    }

    async fn read_response(self, backend: &Backend) -> Result<reqwest::Response> {
        let request = backend
            .client
            .get(self.url(backend))
            .query(&[("authoritative", "1")])
            .header(reqwest::header::CACHE_CONTROL, "no-store");
        #[cfg(target_arch = "wasm32")]
        let request = request.fetch_cache_no_store();
        Ok(request.send().await?.error_for_status()?)
    }

    pub async fn patch(self, backend: &Backend, patch: &Value, atomic: bool) -> PatchOutcome {
        let mut request = backend.client.patch(self.url(backend)).json(patch);
        let atomic_query =
            atomic || (self == Self::Server && patch.get("secureEnvVarsMask").is_some());
        let stamp = atomic_query.then(|| backend.client.observed_capability_stamp());
        if atomic_query {
            request = request.query(&[("conditional", "atomic-v1")]);
        }
        let Ok(response) = request.send().await else {
            return PatchOutcome::Uncertain;
        };
        if let Some((generation, seq)) = stamp
            && response.status() == reqwest::StatusCode::BAD_REQUEST
        {
            backend.client.revoke_server_attestation_at(generation, seq);
            return PatchOutcome::Rejected;
        }
        let Ok(response) = response.error_for_status() else {
            return PatchOutcome::Uncertain;
        };
        match self.read_document(response).await {
            Ok(value) => PatchOutcome::Applied(value),
            Err(_) => PatchOutcome::Uncertain,
        }
    }

    fn validate(self, value: Value) -> Result<Value> {
        let valid = value.as_object().is_some_and(|map| match self {
            Self::Config => map.get("settings").is_none_or(Value::is_object),
            Self::State | Self::Server => true,
        });
        if valid {
            Ok(value)
        } else {
            Err("Invalid preferences owner document".into())
        }
    }
}

/// Recompute the same local edits on fresh state only when the server refused a stale list.
/// Returning false from `merge` keeps the authoritative snapshot without sending a replacement.
pub async fn mutate_recent_folders(
    backend: &Backend,
    merge: impl Fn(&mut Vec<Value>) -> bool,
) -> PatchOutcome {
    const REVISION: &str = "x-codenomad-recent-folders-revision";
    let owner = Owner::State;
    for attempt in 0..3 {
        let Ok(read) = owner.read_response(backend).await else {
            return PatchOutcome::Uncertain;
        };
        if read.status() != reqwest::StatusCode::OK {
            return PatchOutcome::Uncertain;
        }
        let mut revisions = read.headers().get_all(REVISION).into_iter();
        let revision = revisions.next().cloned();
        if revisions.next().is_some() || (attempt > 0 && revision.is_none()) {
            return PatchOutcome::Rejected;
        }
        let Ok(mut state) = owner.read_document(read).await else {
            return PatchOutcome::Uncertain;
        };
        let mut rows = match state.get_mut("recentFolders") {
            Some(Value::Array(rows)) => std::mem::take(rows),
            None | Some(Value::Null) => Vec::new(),
            _ => return PatchOutcome::Rejected,
        };
        if !merge(&mut rows) {
            state["recentFolders"] = Value::Array(rows);
            return PatchOutcome::Applied(state);
        }
        let patch = serde_json::json!({"recentFolders": rows});
        let Some(revision) = revision else {
            return owner.patch(backend, &patch, false).await;
        };
        let request = backend
            .client
            .patch(owner.url(backend))
            .header(REVISION, revision);
        let Ok(response) = request.json(&patch).send().await else {
            return PatchOutcome::Uncertain;
        };
        if response.status() == reqwest::StatusCode::PRECONDITION_FAILED {
            continue;
        }
        if response.status() != reqwest::StatusCode::OK {
            return PatchOutcome::Uncertain;
        }
        return match owner.read_document(response).await {
            Ok(value) if value["recentFolders"].is_array() => PatchOutcome::Applied(value),
            _ => PatchOutcome::Uncertain,
        };
    }
    PatchOutcome::Rejected
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LegacyReplacement {
    pub path: String,
    pub version: String,
}

pub fn parse_legacy_replacement(value: &Value) -> Option<LegacyReplacement> {
    let object = value.as_object()?;
    let path = object
        .get("path")?
        .as_str()
        .filter(|path| {
            !path.is_empty()
                && path.encode_utf16().count() <= 4096
                && !path.contains(char::is_control)
        })?
        .to_owned();
    let version = object
        .get("version")?
        .as_str()
        .filter(|version| {
            !version.is_empty() && version.len() <= 256 && !version.contains(char::is_control)
        })?
        .to_owned();
    Some(LegacyReplacement { path, version })
}

pub struct OpenCodeStatus {
    pub current: Option<String>,
    pub running: Option<String>,
    pub minimum: Option<String>,
    pub recommended: Option<String>,
    pub latest: Option<String>,
    pub update_available: bool,
    pub check_failed: bool,
    pub state: &'static str,
    pub restart: Option<&'static str>,
    pub can_upgrade: bool,
    pub legacy_replacement: Option<LegacyReplacement>,
    pub needs_shared_installation: bool,
    pub foreign_installation: bool,
    pub has_installation_source: bool,
    pub binary_path: Option<String>,
}

pub async fn opencode_status(backend: &Backend, recheck: bool) -> Result<OpenCodeStatus> {
    let mut request = backend
        .client
        .get(format!("{}api/opencode/update", backend.base));
    // The host can spend 60 s on the release lookup before probing the daemon.
    #[cfg(not(target_arch = "wasm32"))]
    {
        request = request.timeout(Duration::from_secs(120));
    }
    if recheck {
        request = request.query(&[("recheck", "1")]);
    }
    let response =
        crate::settings::servers::check_relayed_response(backend, request.send().await?, false)
            .await?;
    open_code_status(read_json(response).await?)
}

fn open_code_status(data: Value) -> Result<OpenCodeStatus> {
    let text = |name: &str| {
        data[name]
            .as_str()
            .filter(|value| {
                !value.is_empty() && value.len() <= 256 && !value.contains(char::is_control)
            })
            .map(str::to_owned)
    };
    let service = data["serviceState"].as_str();
    let state = match (data["state"].as_str(), service) {
        (_, Some("ready" | "restart_available")) => "connected",
        (_, Some("error")) => "serviceError",
        (_, Some("restart_required" | "incompatible")) => "update_required",
        (Some("ready"), _) => "disconnected",
        (Some("missing"), _) => "missing",
        (Some("update_required"), _) => "update_required",
        (Some("error"), _) => "error",
        _ => return Err("Invalid OpenCode status".into()),
    };
    let legacy_present = !data["legacyReplacement"].is_null();
    let legacy_replacement = parse_legacy_replacement(&data["legacyReplacement"]);
    Ok(OpenCodeStatus {
        state,
        restart: match service {
            Some("restart_available") => Some("settings.opencode.setup.restartAvailable"),
            Some("restart_required") => Some("settings.opencode.setup.restartRequired"),
            _ => None,
        },
        current: text("currentVersion"),
        running: text("daemonVersion"),
        minimum: text("minimumVersion"),
        recommended: text("recommendedVersion"),
        latest: text("latestVersion"),
        update_available: data["updateAvailable"] == true,
        check_failed: data["checkError"] == "update_check_failed",
        can_upgrade: data["canUpgrade"] == true
            && (!legacy_present || legacy_replacement.is_some()),
        legacy_replacement,
        needs_shared_installation: data["needsSharedInstallation"] == true,
        foreign_installation: data["foreignInstallation"].is_object()
            && data["installationSource"] != "managed",
        has_installation_source: data["installationSource"]
            .as_str()
            .is_some_and(|source| !source.is_empty()),
        binary_path: data["binaryPath"]
            .as_str()
            .filter(|p| !p.is_empty() && p.len() <= 32768 && !p.contains(char::is_control))
            .map(str::to_owned),
    })
}

#[cfg(test)]
#[test]
fn setup_status_distinguishes_daemon_from_executable_and_redacts_invalid_fields() {
    let data = serde_json::json!({
        "state":"ready", "serviceState":"stopped", "currentVersion":"2.3.0",
        "daemonVersion":"line\nbreak", "minimumVersion":"2.2.3"
    });
    let status = open_code_status(data).unwrap();
    assert_eq!(status.state, "disconnected");
    assert_eq!(status.current.as_deref(), Some("2.3.0"));
    assert!(status.running.is_none());
    assert!(open_code_status(serde_json::json!({"state":"unrecognized"})).is_err());
}

#[cfg(test)]
#[test]
fn setup_status_keeps_restart_decisions_separate_from_update_lookup() {
    for (service, state, label) in [
        (
            "restart_available",
            "connected",
            "settings.opencode.setup.restartAvailable",
        ),
        (
            "restart_required",
            "update_required",
            "settings.opencode.setup.restartRequired",
        ),
    ] {
        let status = open_code_status(serde_json::json!({
            "state":"ready", "serviceState":service, "currentVersion":"2.3.0",
            "daemonVersion":"2.2.5", "checkError":"update_check_failed"
        }))
        .unwrap();
        assert_eq!(status.state, state);
        assert_eq!(status.restart, Some(label));
        assert_eq!(status.running.as_deref(), Some("2.2.5"));
        assert!(status.check_failed);
        assert!(!status.update_available);
    }
}

fn preferences_watch_backoff(consecutive_failures: u32) -> Duration {
    Duration::from_millis(250 * (1u64 << consecutive_failures.min(5)))
}

/// Host preferences subscription with an optional workspace filter for Mission events.
pub struct PreferencesWatch {
    _cancel: crate::Sender<()>,
    closed: crate::Receiver<()>,
    dirty: Arc<AtomicU16>,
    connected: Arc<std::sync::atomic::AtomicBool>,
    missions: Arc<Mutex<Vec<crate::transport::WorkspaceEvent>>>,
    sidecars: Arc<Mutex<Vec<crate::transport::WorkspaceEvent>>>,
    client_id: String,
    project: Option<String>,
}
impl PreferencesWatch {
    pub fn task(
        mut backend: Backend,
        project: Option<&str>,
        wake: Wake,
    ) -> (Self, impl std::future::Future<Output = ()> + 'static) {
        let (hold, cancel) = crate::bounded(1);
        let (close, closed) = crate::bounded(1);
        let dirty = Arc::new(AtomicU16::new(0));
        let notices = dirty.clone();
        let connected = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let connected_state = connected.clone();
        let missions = Arc::new(Mutex::new(Vec::new()));
        let mission_notices = missions.clone();
        let sidecars = Arc::new(Mutex::new(Vec::new()));
        let sidecar_notices = sidecars.clone();
        let project = project.map(str::to_owned);
        backend.workspace = project.clone().unwrap_or_default();
        backend.session.clear();
        backend.client_id.push_str("-preferences");
        let client_id = backend.client_id.clone();
        let run = async move {
            let mut disconnected = false;
            let mut consecutive_failures: u32 = 0;
            for epoch in 1u64.. {
                if cancel.is_closed() {
                    break;
                }
                if backend.client.tracks_server_attestation()
                    || (epoch > 1 && backend.client.needs_capability_recheck())
                {
                    enum Attest {
                        Done(crate::history::Result<()>),
                        Cancelled,
                    }
                    let outcome = futures_lite::future::or(
                        async {
                            let _ = cancel.recv().await;
                            Attest::Cancelled
                        },
                        async { Attest::Done(backend.attest_server().await.map(|_| ())) },
                    )
                    .await;
                    match outcome {
                        Attest::Cancelled => break,
                        Attest::Done(Ok(())) => {}
                        Attest::Done(Err(err)) => {
                            if crate::http::authentication_expired(&err) {
                                notices.fetch_or(4, SeqCst);
                                break;
                            }
                            if !disconnected {
                                disconnected = true;
                                if notices.fetch_or(64, SeqCst) & 64 == 0 {
                                    wake();
                                }
                            }
                            let delay = preferences_watch_backoff(consecutive_failures);
                            consecutive_failures = consecutive_failures.saturating_add(1);
                            futures_lite::future::or(
                                async {
                                    let _ = cancel.recv().await;
                                },
                                runtime::sleep(delay),
                            )
                            .await;
                            continue;
                        }
                    }
                }
                let (output, events) = crate::bounded(16);
                let state = Arc::new(stream::State::default());
                let cancel_state = state.clone();
                let cancel_watch = cancel.clone();
                let (done_watch_tx, done_watch_rx) = crate::bounded::<()>(1);
                let mut opened = false;
                let (result, ((), ())) = futures_lite::future::zip(
                    async {
                        let output = output;
                        let res = stream::read(&backend, epoch, &output, &state).await;
                        drop(done_watch_tx);
                        res
                    },
                    futures_lite::future::zip(
                        async {
                            while let Ok(event) = events.recv().await {
                                let flag = match event {
                                    Input::Opened(e) => {
                                        opened = true;
                                        connected_state.store(true, SeqCst);
                                         if e > 1 { 11 | 16 | 32 | 128 | 256 } else { 11 | 32 | 256 }
                                    }
                                     Input::Hint(_, _, _) => 11 | 16 | 32 | 128 | 256,
                                    Input::Preferences(Owner::Config) => 1,
                                    Input::Preferences(Owner::State) => 2,
                                    Input::Preferences(Owner::Server) => 32,
                                    Input::Workspace(
                                        _,
                                        crate::transport::WorkspaceEvent::MemoryChanged,
                                     ) => 8,
                                     Input::Workspace(_, crate::transport::WorkspaceEvent::DeviceRequestsChanged) => 256,
                                    Input::Workspace(
                                        _,
                                        event @ (crate::transport::WorkspaceEvent::SidecarUpdated(_)
                                        | crate::transport::WorkspaceEvent::SidecarRemoved { .. }),
                                    ) => {
                                        let mut batch = sidecar_notices.lock().unwrap();
                                        let overflow = if batch.len() == 128 {
                                            batch.clear();
                                            true
                                        } else {
                                            false
                                        };
                                        batch.push(event);
                                        drop(batch);
                                        wake();
                                        if overflow { 128 } else { 0 }
                                    }
                                    Input::Workspace(
                                        _,
                                        event @ (crate::transport::WorkspaceEvent::MissionChanged { .. }
                                        | crate::transport::WorkspaceEvent::MissionsReconnected { .. }
                                        | crate::transport::WorkspaceEvent::MissionActivityChanged {
                                            ..
                                        }
                                        | crate::transport::WorkspaceEvent::SessionGoalChanged {
                                            ..
                                        }),
                                    ) => {
                                        let mut batch = mission_notices.lock().unwrap();
                                        let overflow = if batch.len() == 128 {
                                            batch.clear();
                                            true
                                        } else {
                                            false
                                        };
                                        batch.push(event);
                                        drop(batch);
                                        wake();
                                        if overflow { 16 } else { 0 }
                                    }
                                    _ => 0,
                                };
                                if flag != 0 && notices.fetch_or(flag, SeqCst) & flag != flag {
                                    wake();
                                }
                            }
                        },
                        async {
                            futures_lite::future::or(
                                async {
                                    let _ = cancel_watch.recv().await;
                                    cancel_state.cancel();
                                },
                                async {
                                    let _ = done_watch_rx.recv().await;
                                },
                            )
                            .await;
                        },
                    ),
                )
                .await;
                connected_state.store(false, SeqCst);
                if cancel.is_closed() || state.is_cancelled() {
                    break;
                }
                if opened {
                    disconnected = false;
                    consecutive_failures = 0;
                }
                if result
                    .as_ref()
                    .is_err_and(crate::http::authentication_expired)
                {
                    notices.fetch_or(4, SeqCst);
                    break;
                }
                if !disconnected {
                    disconnected = true;
                    if notices.fetch_or(64, SeqCst) & 64 == 0 {
                        wake();
                    }
                }
                let delay = preferences_watch_backoff(consecutive_failures);
                consecutive_failures = consecutive_failures.saturating_add(1);
                futures_lite::future::or(
                    async {
                        let _ = cancel.recv().await;
                    },
                    runtime::sleep(delay),
                )
                .await;
            }
            // The EventSource/HTTP response has been dropped before releasing the next reader.
            connected_state.store(false, SeqCst);
            drop(close);
            wake();
        };
        (
            Self {
                _cancel: hold,
                closed,
                dirty,
                connected,
                missions,
                sidecars,
                client_id,
                project,
            },
            run,
        )
    }

    pub fn client_id(&self) -> &str {
        &self.client_id
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(SeqCst)
    }

    pub fn take(&self) -> (bool, bool) {
        let bits = self.dirty.fetch_and(!3, SeqCst);
        (bits & 1 != 0, bits & 2 != 0)
    }

    pub fn take_authentication_required(&self) -> bool {
        self.dirty.fetch_and(!4, SeqCst) & 4 != 0
    }

    pub fn take_memory_changed(&self) -> bool {
        self.dirty.fetch_and(!8, SeqCst) & 8 != 0
    }

    pub fn take_device_requests_changed(&self) -> bool {
        self.dirty.fetch_and(!256, SeqCst) & 256 != 0
    }

    pub fn take_missions(&self) -> (bool, Vec<crate::transport::WorkspaceEvent>) {
        let reconnect = self.dirty.fetch_and(!16, SeqCst) & 16 != 0;
        (
            reconnect,
            std::mem::take(&mut *self.missions.lock().unwrap()),
        )
    }

    pub fn take_sidecars(&self) -> (bool, Vec<crate::transport::WorkspaceEvent>) {
        let reconnect = self.dirty.fetch_and(!128, SeqCst) & 128 != 0;
        (
            reconnect,
            std::mem::take(&mut *self.sidecars.lock().unwrap()),
        )
    }

    pub fn project(&self) -> Option<&str> {
        self.project.as_deref()
    }

    pub fn take_server_changed(&self) -> bool {
        self.dirty.fetch_and(!32, SeqCst) & 32 != 0
    }

    pub fn take_disconnected(&self) -> bool {
        self.dirty.fetch_and(!64, SeqCst) & 64 != 0
    }

    pub fn stop(self) -> crate::Receiver<()> {
        self.closed
    }
}

#[cfg(test)]
#[test]
fn preferences_watch_backoff_progression_and_reset_after_opened() {
    assert_eq!(preferences_watch_backoff(0), Duration::from_millis(250));
    assert_eq!(preferences_watch_backoff(1), Duration::from_millis(500));
    assert_eq!(preferences_watch_backoff(2), Duration::from_secs(1));
    assert_eq!(preferences_watch_backoff(3), Duration::from_secs(2));
    assert_eq!(preferences_watch_backoff(4), Duration::from_secs(4));
    assert_eq!(preferences_watch_backoff(5), Duration::from_secs(8));
    assert_eq!(preferences_watch_backoff(9), Duration::from_secs(8));

    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::sync::atomic::AtomicUsize;
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };

        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = format!("http://{}/", listener.local_addr().unwrap());
                let opens = Arc::new(AtomicUsize::new(0));
                let (done_tx, done_rx) = crate::bounded::<()>(1);
                let opens_srv = opens.clone();
                let server = tokio::spawn(async move {
                    while let Ok((mut sock, _)) = listener.accept().await {
                        let mut buf = [0u8; 4096];
                        let n = sock.read(&mut buf).await.unwrap_or(0);
                        let req = String::from_utf8_lossy(&buf[..n]);
                        if req.starts_with("GET /api/events?") {
                            let count = opens_srv.fetch_add(1, SeqCst) + 1;
                            let _ = sock
                                .write_all(
                                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                                )
                                .await;
                            let _ = sock.flush().await;
                            if count >= 6 {
                                let _ = done_tx.try_send(());
                                // Keep open until watch stops.
                                let _ = sock.read(&mut buf).await;
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(15)).await;
                        }
                    }
                });

                let backend = Backend::unauthenticated(&addr).unwrap();
                let (watch, task) = PreferencesWatch::task(backend, None, Arc::new(|| {}));
                let runner = tokio::spawn(task);
                // Without resetting backoff after `Input::Opened`, 6 opens take >15s.
                // With reset to 250ms, 5 reconnects take ~1.25s.
                tokio::time::timeout(Duration::from_secs(4), done_rx.recv())
                    .await
                    .expect("PreferencesWatch must reset backoff to 250ms after Input::Opened")
                    .unwrap();
                let closed = watch.stop();
                let _ = tokio::time::timeout(Duration::from_secs(2), closed.recv()).await;
                runner.abort();
                server.abort();
            });
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn config_owner_round_trips_transcript_custom_preset() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
        let custom = serde_json::json!({
            "showThinkingBlocks": true,
            "thinkingBlocksExpansion": "expanded",
            "toolCallExpansionDefaults": {
                "preset": "custom",
                "thinking": "expanded",
                "tools": {
                    "bash": "collapsed",
                    "read": "hidden",
                    "other": "collapsed"
                }
            },
            "toolOutputExpansion": "collapsed",
            "diagnosticsExpansion": "hidden",
            "systemMessagesVisibility": "hidden",
            "toolGroupVisibility": "collapsed",
            "toolInputsVisibility": "hidden",
            "showUsageMetrics": false,
            "usageMetricsExpansion": "collapsed"
        });
        let doc = serde_json::json!({
            "settings": {
                "toolCallExpansionDefaults": { "preset": "balanced" },
                "transcriptCustomPreset": custom
            }
        });
        let server_doc = doc.clone();
        let server = tokio::spawn(async move {
            let mut seen_patch_body = None;
            for expected_method in ["PATCH", "GET"] {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end = loop {
                    let n = stream.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break pos + 4;
                    }
                };
                let headers = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                assert!(
                    headers.starts_with(expected_method),
                    "expected {expected_method}, got {headers}"
                );
                let content_len = headers
                    .lines()
                    .find_map(|line| {
                        let (k, v) = line.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while buf.len() < header_end + content_len {
                    let n = stream.read(&mut chunk).await.unwrap();
                    assert!(n > 0);
                    buf.extend_from_slice(&chunk[..n]);
                }
                if expected_method == "PATCH" {
                    let body: Value =
                        serde_json::from_slice(&buf[header_end..header_end + content_len]).unwrap();
                    seen_patch_body = Some(body);
                }
                let payload = serde_json::to_string(&server_doc).unwrap();
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    payload.len(),
                    payload
                );
                stream.write_all(response.as_bytes()).await.unwrap();
            }
            seen_patch_body.unwrap()
        });

        let applied = match Owner::Config.patch(&backend, &doc, false).await {
            PatchOutcome::Applied(value) => value,
            other => panic!("expected Applied, got {other:?}"),
        };
        assert_eq!(applied, doc);
        let read_back = Owner::Config.read(&backend).await.unwrap();
        assert_eq!(read_back, doc);
        let sent_body = server.await.unwrap();
        assert_eq!(sent_body, doc);
    });
}
