//! State shared by every route: the open workspaces, the native client, the event
//! fan-out and the per-domain slots, plus the JSON error shape of the reference.
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::PathBuf,
    sync::{Arc, atomic::AtomicU64},
    time::{Duration, Instant},
};

use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{auth, events, files::watch, opencode::Native, shared::panic_guard::Lock};

pub type Shared = Arc<App>;
pub type Error = (Status, Json<Value>);

pub struct App {
    pub auth: auth::Auth,
    pub port: u16,
    pub data: PathBuf,
    pub root: PathBuf,
    /// `--unrestricted-root`: the folder browser and new workspaces are not limited to `root`.
    pub unrestricted: bool,
    /// The authorized filesystem root: `root`, or empty (any local absolute path) when unrestricted.
    pub scope: PathBuf,
    pub settings: crate::settings::Settings,
    pub meta: Value,
    pub releases: crate::meta::releases::Monitor,
    pub native: Native,
    pub binary: PathBuf,
    pub inner: Arc<Lock<Inventory>>,
    pub events: Arc<events::Hub>,
    pub extension_jobs: Arc<Semaphore>,
    pub devices: Option<Arc<Lock<auth::devices::Devices>>>,
    pub device_approval_enabled: bool,
    pub remote_control: crate::remote_control::Manager,
    pub opened: Notify,
    pub workspace_closed: Notify,
    pub favorite_source: Uuid,
    pub favorite_revision: AtomicU64,
    pub favorite_scan: Arc<Semaphore>,
    pub session_cleanup: crate::sessions::cleanup::Fence,
    pub history_placements: crate::sessions::history::PlacementFlights,
    pub file_watches: Lock<watch::Watches>,
    pub file_reader: Semaphore,
    pub mission_reads: bool,
    /// The record of the Missions the server runs itself, once open.
    pub missions: std::sync::OnceLock<crate::missions::engine::Record>,
    /// Why the Missions the plugin paused for this server are not in its record yet.
    pub missions_held: Lock<Option<String>>,
    /// Scripted answers of the Mission engine, for the tests of the HTTP routes.
    #[cfg(test)]
    pub mission_script: std::sync::OnceLock<Box<dyn Fn(&str, Value) -> (Status, Value) + Send + Sync>>,
    /// Conversations that started to work since the tool links last looked where they are.
    pub link_callers: Lock<HashSet<String>>,
    /// Folders where a conversation worked, as the tool links remember them (`tool_link::Place`).
    pub(crate) link_places: Lock<std::collections::HashMap<String, crate::tool_link::Place>>,
    /// The server gives tools: conversations at work are noted, to link their folders.
    pub link_served: std::sync::atomic::AtomicBool,
    /// A send found its folder without them.
    pub link_wake: Notify,
    /// Another CodeNomad server runs: only the folders of the open projects are linked, and texts are written only in
    /// their conversations.
    pub link_shared: std::sync::atomic::AtomicBool,
    /// How the folders linked for them stand (`tool_link::Listed`).
    pub(crate) link_listed: std::sync::Arc<crate::tool_link::Listed>,
    pub mission_read_slot: Semaphore,
    pub linked_events: crate::worktrees::linked::EventCache,
    pub linked_authority_changed: Notify,
    pub session_placement: Lock<SessionPlacementTracker>,
    pub session_placement_changed: Notify,
    pub active_cursors: Lock<std::collections::VecDeque<ActiveCursor>>,
    /// The published automation bridge token.
    pub bridge_token: Option<String>,
    pub automation_pins: crate::automation::Pins,
    /// The window each conversation inspected, for the automation tools this server answers.
    pub(crate) automation_selections: crate::automation::Selections,
    pub wake_lock: crate::host::wake_lock::ActivityWakeLock,
    pub mission_control_slot: Semaphore,
    pub sidecars: Lock<Vec<crate::sidecars::SideCar>>,
    pub usage: crate::usage::Usage,
    pub provider_usage: Arc<crate::provider_usage::State>,
    pub previews: crate::previews::Previews,
    pub native_browser: crate::native_browser::Holds,
    pub integration_catalog: crate::plugin_controls::catalog::CatalogSource,
    pub integration_attachments: crate::integrations::attachments::SessionQueue,
    pub temporary_workspaces: Option<crate::temporary_workspaces::TemporaryFolderRegistry>,
    pub service_activation: crate::opencode::service_action::Activation,
    pub live_voice: crate::speech::live::LiveVoiceGateway,
    pub panel_plugin_data: crate::extensions::PluginDataStore,
    pub instructions: crate::session_instructions::Written,
    pub direct: crate::direct::DirectState,
    pub push: crate::push::PushState,
    pub telegram: crate::telegram::TelegramState,
    pub discord: crate::discord::DiscordState,
    pub slack: crate::slack::SlackState,
}

pub struct ActiveCursor {
    pub token: String,
    pub workspace_id: Uuid,
    pub after_session: String,
    pub prefix_placement_rev: u64,
}

#[derive(Default)]
pub struct SessionPlacementTracker {
    rev: u64,
    by_session: HashMap<String, u64>,
    order: std::collections::VecDeque<(String, u64)>,
    global_fallback_rev: u64,
    in_flight: HashMap<String, usize>,
    in_flight_any: usize,
    /// Conversations OpenCode is deleting.
    deleting: HashMap<String, usize>,
}

/// RAII guard fencing brokered session moves/deletes through `/api/session/active` publication
/// from before upstream dispatch until after upstream settlement.
pub struct PlacementMutationGuard<'a> {
    app: &'a App,
    session_id: Option<String>,
    deletion: bool,
}

impl Drop for PlacementMutationGuard<'_> {
    fn drop(&mut self) {
        let mut tracker = self.app.session_placement.lock().unwrap();
        if let Some(ref sid) = self.session_id {
            let held = if self.deletion { &mut tracker.deleting } else { &mut tracker.in_flight };
            if let Some(count) = held.get_mut(sid.as_str()) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    held.remove(sid.as_str());
                }
            }
        } else {
            tracker.in_flight_any = tracker.in_flight_any.saturating_sub(1);
        }
        Self::bump_locked(&mut tracker, self.session_id.as_deref());
        drop(tracker);
        self.app.session_placement_changed.notify_waiters();
    }
}

impl PlacementMutationGuard<'_> {
    fn bump_locked(tracker: &mut SessionPlacementTracker, session_id: Option<&str>) {
        const MAX_TRACKED_PLACEMENT_CHANGES: usize = 2048;
        tracker.rev = tracker.rev.wrapping_add(1).max(1);
        let rev = tracker.rev;
        if let Some(sid) = session_id {
            tracker.by_session.insert(sid.to_owned(), rev);
            tracker.order.push_back((sid.to_owned(), rev));
            while tracker.order.len() > MAX_TRACKED_PLACEMENT_CHANGES {
                if let Some((old_sid, old_rev)) = tracker.order.pop_front()
                    && tracker.by_session.get(&old_sid) == Some(&old_rev)
                {
                    tracker.by_session.remove(&old_sid);
                    tracker.global_fallback_rev = tracker.global_fallback_rev.max(old_rev);
                }
            }
        } else {
            tracker.global_fallback_rev = rev;
        }
    }
}

#[derive(Default)]
pub struct EarlyCancellations(VecDeque<(String, Instant)>);
impl EarlyCancellations {
    pub(crate) fn cancel(&mut self, key: String, now: Instant) {
        self.0.retain(|(id, _)| id != &key);
        self.0.push_back((key, now + Duration::from_secs(30)));
        if self.0.len() > 1024 {
            self.0.pop_front();
        }
    }
    pub(crate) fn admits(&mut self, key: &str, now: Instant) -> bool {
        if self.0.iter().any(|(id, until)| id == key && *until > now) {
            return false;
        }
        self.0.retain(|(id, _)| id != key);
        true
    }
}

#[derive(Default)]
pub struct Inventory {
    pub workspaces: Vec<Workspace>,
    pub connections: HashMap<(String, String), events::Client>,
    pub generation: u64,
    pub status: &'static str,
    pub pending: HashMap<String, CancellationToken>,
    pub released: HashMap<Uuid, String>,
    pub early_cancellations: EarlyCancellations,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    pub id: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    pub path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub status: &'static str,
    pub proxy_path: String,
    pub binary_id: PathBuf,
    pub binary_label: String,
    pub created_at: String,
    pub updated_at: String,
    pub location: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temporary: Option<bool>,
}

impl App {
    pub fn new(
        auth: auth::Auth,
        port: u16,
        data: PathBuf,
        root: PathBuf,
        unrestricted: bool,
        settings: crate::settings::Settings,
        meta: Value,
        native: Native,
        binary: PathBuf,
        devices: Option<Arc<Lock<auth::devices::Devices>>>,
        watches: watch::Watches,
    ) -> Self {
        let remote_control = crate::remote_control::Manager::new(&data);
        let direct = crate::direct::DirectState::new(&data);
        let push = crate::push::PushState::new(&data);
        let telegram = crate::telegram::TelegramState::new(&data);
        let discord = crate::discord::DiscordState::new(&data);
        let slack = crate::slack::SlackState::new(&data);
        let events = Arc::new(events::Hub::default());
        let integration_catalog = crate::plugin_controls::catalog::CatalogSource::new(
            Some(data.join("integrations-catalog.json")),
            Arc::downgrade(&events),
        );
        let scope = if unrestricted { PathBuf::new() } else { root.clone() };
        native.attach_settings(settings.location.config.clone());
        if crate::storage::remember_legacy_owners(&settings).is_err() {
            crate::host::log_file::warn("storage", "Could not record legacy history owners");
        }
        let temporary_workspaces = crate::temporary_workspaces::TemporaryFolderRegistry::open(
            settings.location.base.join("temporary-workspaces"),
            settings.location.base.join("temporary-workspaces.json"),
            &scope,
        )
        .map_err(|err| eprintln!("Temporary workspaces are unavailable: {err}"))
        .ok();
        Self {
            releases: crate::meta::releases::Monitor::new(&settings),
            sidecars: Lock::new(crate::sidecars::load(&settings.owner(crate::settings::Kind::Config, "server"))),
            usage: Default::default(),
            provider_usage: Default::default(),
            previews: Default::default(),
            native_browser: Default::default(),
            integration_catalog,
            integration_attachments: Default::default(),
            temporary_workspaces,
            service_activation: Default::default(),
            live_voice: Default::default(),
            panel_plugin_data: Default::default(),
            instructions: Default::default(),
            direct,
            push,
            telegram,
            discord,
            slack,
            bridge_token: crate::automation::new_token(),
            automation_pins: Default::default(),
            automation_selections: Default::default(),
            wake_lock: crate::host::wake_lock::ActivityWakeLock::new(settings.keep_computer_awake()),
            auth,
            port,
            data,
            scope,
            root,
            unrestricted,
            settings,
            meta,
            native,
            binary,
            inner: Default::default(),
            events,
            extension_jobs: Arc::new(Semaphore::new(2)),
            devices,
            device_approval_enabled: crate::config::serve() && !crate::bench::native_endpoint_set(),
            remote_control,
            opened: Notify::new(),
            workspace_closed: Notify::new(),
            favorite_source: Uuid::new_v4(),
            favorite_revision: 1.into(),
            favorite_scan: Arc::new(Semaphore::new(1)),
            session_cleanup: Default::default(),
            history_placements: Default::default(),
            file_watches: Lock::new(watches),
            file_reader: Semaphore::new(1),
            mission_reads: crate::config::serve() || crate::bench::missions_read(),
            missions: Default::default(),
            missions_held: Default::default(),
            #[cfg(test)]
            mission_script: Default::default(),
            link_callers: Default::default(),
            link_places: Default::default(),
            link_served: Default::default(),
            link_wake: Notify::new(),
            link_shared: Default::default(),
            link_listed: Default::default(),
            mission_read_slot: Semaphore::new(1),
            linked_events: Default::default(),
            linked_authority_changed: Notify::new(),
            session_placement: Default::default(),
            session_placement_changed: Notify::new(),
            active_cursors: Default::default(),
            mission_control_slot: Semaphore::new(1),
        }
    }
    pub fn workspace(&self, id: &str) -> Result<Workspace, Error> {
        self.inner.lock().unwrap().workspaces.iter().find(|w| w.id.to_string() == id).cloned().ok_or_else(not_found)
    }
    pub fn workspace_current(&self, w: &Workspace) -> bool {
        self.inner.lock().unwrap().workspaces.iter().find(|fresh| fresh.id == w.id).is_some_and(|fresh| {
            fresh.path == w.path && fresh.location == w.location && fresh.created_at == w.created_at
        })
    }
    pub async fn wait_workspace_closed(&self, workspace: &Workspace) {
        loop {
            let notified = self.workspace_closed.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if !self
                .inner
                .lock()
                .unwrap()
                .workspaces
                .iter()
                .any(|current| current.id == workspace.id && current.path == workspace.path)
            {
                return;
            }
            notified.await;
        }
    }
    pub(crate) fn native_connection(&self) -> Arc<dyn crate::opencode_wire::NativeConnection> {
        Arc::new(self.native.clone())
    }
    pub fn any_workspace(&self) -> Option<Workspace> {
        let inner = self.inner.lock().unwrap();
        inner.workspaces.iter().find(|w| w.status == "ready").or_else(|| inner.workspaces.first()).cloned()
    }
    pub fn note_session_placement_change(&self, session_id: Option<&str>) {
        let mut tracker = self.session_placement.lock().unwrap();
        PlacementMutationGuard::bump_locked(&mut tracker, session_id);
        drop(tracker);
        self.session_placement_changed.notify_waiters();
    }
    pub fn begin_session_placement_mutation(&self, session_id: Option<&str>) -> PlacementMutationGuard<'_> {
        let mut tracker = self.session_placement.lock().unwrap();
        if let Some(sid) = session_id {
            *tracker.in_flight.entry(sid.to_owned()).or_insert(0) += 1;
        } else {
            tracker.in_flight_any += 1;
        }
        PlacementMutationGuard::bump_locked(&mut tracker, session_id);
        drop(tracker);
        self.session_placement_changed.notify_waiters();
        PlacementMutationGuard { app: self, session_id: session_id.map(str::to_owned), deletion: false }
    }
    /// A deletion may last: `/api/session/active` leaves its conversation out and answers for the
    /// others, and anything read before it began counts as changed.
    pub fn begin_session_deletion(&self, session_id: &str) -> PlacementMutationGuard<'_> {
        let mut tracker = self.session_placement.lock().unwrap();
        *tracker.deleting.entry(session_id.to_owned()).or_insert(0) += 1;
        PlacementMutationGuard::bump_locked(&mut tracker, Some(session_id));
        drop(tracker);
        self.session_placement_changed.notify_waiters();
        PlacementMutationGuard { app: self, session_id: Some(session_id.to_owned()), deletion: true }
    }
    pub fn session_being_deleted(&self, session_id: &str) -> bool {
        self.session_placement.lock().unwrap().deleting.contains_key(session_id)
    }
    pub fn session_placement_snapshot(&self) -> u64 {
        self.session_placement.lock().unwrap().rev
    }
    pub fn session_placement_changed_since(&self, since_rev: u64, session_ids: &[String]) -> bool {
        let tracker = self.session_placement.lock().unwrap();
        if tracker.in_flight_any > 0 || tracker.global_fallback_rev > since_rev {
            return true;
        }
        session_ids.iter().any(|sid| {
            tracker.in_flight.contains_key(sid.as_str()) || tracker.by_session.get(sid).is_some_and(|&r| r > since_rev)
        })
    }
    pub fn session_placement_changed_ids(&self, since_rev: u64, session_ids: &[String]) -> Vec<String> {
        let tracker = self.session_placement.lock().unwrap();
        if tracker.in_flight_any > 0 || tracker.global_fallback_rev > since_rev {
            return session_ids.to_vec();
        }
        session_ids
            .iter()
            .filter(|sid| {
                tracker.in_flight.contains_key(sid.as_str())
                    || tracker.by_session.get(sid.as_str()).is_some_and(|&r| r > since_rev)
            })
            .cloned()
            .collect()
    }
    pub fn session_placement_changed_at_or_before(&self, since_rev: u64, watermark: &str) -> bool {
        let tracker = self.session_placement.lock().unwrap();
        if tracker.in_flight_any > 0 || tracker.global_fallback_rev > since_rev {
            return true;
        }
        tracker.in_flight.keys().any(|sid| sid.as_str() <= watermark)
            || tracker.by_session.iter().any(|(sid, &r)| r > since_rev && sid.as_str() <= watermark)
    }
    pub fn issue_active_cursor(&self, workspace_id: Uuid, after_session: String, prefix_placement_rev: u64) -> String {
        const MAX_ACTIVE_CURSORS: usize = 64;
        let token = Uuid::new_v4().to_string();
        let mut cursors = self.active_cursors.lock().unwrap();
        if cursors.len() >= MAX_ACTIVE_CURSORS {
            cursors.pop_front();
        }
        cursors.push_back(ActiveCursor { token: token.clone(), workspace_id, after_session, prefix_placement_rev });
        token
    }
    pub fn resolve_active_cursor(&self, workspace_id: Uuid, token: &str) -> Option<(String, u64)> {
        self.active_cursors
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|entry| entry.token == token && entry.workspace_id == workspace_id)
            .map(|entry| (entry.after_session.clone(), entry.prefix_placement_rev))
    }
    pub fn current_binary(&self) -> PathBuf {
        self.native.binary().map(PathBuf::from).unwrap_or_else(|| self.binary.clone())
    }
    pub async fn prepare_extensions(self: &Arc<Self>, endpoint: &Arc<crate::opencode_wire::Endpoint>) {
        crate::bundled_plugins::lifecycle::prepare(self, endpoint).await;
    }
    pub async fn adopt_configured_opencode_binary(self: &Arc<Self>) {
        crate::opencode::adopt_configured_binary(self).await;
        crate::opencode::login_start::refresh(self);
    }
    pub async fn start_remote_control(self: &Arc<Self>, headers: HeaderMap) -> Response {
        crate::remote_control::start_route(State(Arc::clone(self)), headers).await
    }
    pub async fn cancel_remote_control(self: &Arc<Self>, headers: HeaderMap) -> Response {
        crate::remote_control::cancel_route(State(Arc::clone(self)), headers).await
    }
    pub async fn stop_remote_control(self: &Arc<Self>) -> Response {
        crate::remote_control::stop_route(State(Arc::clone(self))).await
    }
}

/// Internal failures are also kept, with their call site, for `codenomad.inspect`.
#[track_caller]
pub fn error(code: Status, message: &str) -> Error {
    crate::diagnostics::error(code.as_u16(), message, std::panic::Location::caller());
    (code, Json(json!({"error": message})))
}
pub fn error_silent(code: Status, message: &str) -> Error {
    (code, Json(json!({"error": message})))
}
pub fn unavailable() -> Response {
    error(Status::NOT_IMPLEMENTED, "Route not implemented in this prototype").into_response()
}
pub fn not_found() -> Error {
    error(Status::NOT_FOUND, "Workspace not found")
}
pub fn now() -> String {
    crate::shared::time::now_rfc3339_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn early_cancellation_keeps_exact_identity_until_its_deadline() {
        let now = Instant::now();
        let mut cancelled = EarlyCancellations::default();
        cancelled.cancel("departing".into(), now);
        assert!(!cancelled.admits("departing", now));
        assert!(!cancelled.admits("departing", now + Duration::from_millis(29_999)));
        assert!(cancelled.admits("other", now));
        assert_eq!(cancelled.0.len(), 1);
        assert!(cancelled.admits("departing", now + Duration::from_secs(30)));
        assert!(cancelled.0.is_empty());
    }

    #[test]
    fn repeated_cancellation_refreshes_ttl_and_eviction_order_with_a_fixed_bound() {
        let now = Instant::now();
        let mut cancelled = EarlyCancellations::default();
        for i in 0..1024 {
            cancelled.cancel(i.to_string(), now);
        }
        cancelled.cancel("0".into(), now + Duration::from_secs(5));
        cancelled.cancel("new".into(), now + Duration::from_secs(5));
        assert_eq!(cancelled.0.len(), 1024);
        assert!(cancelled.admits("1", now + Duration::from_secs(5)));
        assert!(!cancelled.admits("0", now + Duration::from_secs(30)));
        assert!(!cancelled.admits("new", now + Duration::from_secs(30)));
        assert!(cancelled.admits("0", now + Duration::from_secs(35)));
        assert!(cancelled.admits("new", now + Duration::from_secs(35)));
    }
}
