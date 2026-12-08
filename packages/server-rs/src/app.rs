//! State shared by every route: the open workspaces, the native client, the event
//! fan-out and the per-domain slots, plus the JSON error shape of the reference.
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, atomic::AtomicU64},
};

use axum::{
    Json,
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use chrono::{SecondsFormat, Utc};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::{auth, events, files::watch, missions, opencode::Native, shared::panic_guard::Lock};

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
    pub inner: Lock<Inventory>,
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
    pub mission_read_slot: Semaphore,
    pub linked_events: crate::worktrees::linked::EventCache,
    pub linked_authority_changed: Notify,
    pub session_placement: Lock<SessionPlacementTracker>,
    pub session_placement_changed: Notify,
    pub(crate) active_checkout_proofs: crate::opencode::proxy::active_sessions::cached::Proofs,
    pub(crate) active_inventory: crate::opencode::proxy::active_sessions::activity::Activity,
    pub active_cursors: Lock<std::collections::VecDeque<ActiveCursor>>,
    pub mission_bridge: Option<String>,
    /// The published automation bridge token: the Missions fixture's when it runs, else fresh.
    pub bridge_token: Option<String>,
    pub human_answer: missions::human_answer::InFlight,
    pub automation_pins: crate::automation::Pins,
    pub mission_control_slot: Semaphore,
    pub mission_creations: missions::creation_admission::Creations,
    pub calendar_taken_over: missions::calendars::TakenOver,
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
    pub(crate) locations: crate::opencode::session_placement::Locations,
}

impl SessionPlacementTracker {
    pub(crate) fn revision(&self) -> u64 {
        self.rev
    }

    pub(crate) fn changed(&self, since: u64, session: &str) -> bool {
        self.in_flight_any > 0
            || self.global_fallback_rev > since
            || self.in_flight.contains_key(session)
            || self.by_session.get(session).is_some_and(|rev| *rev > since)
    }
}

/// RAII guard fencing brokered session moves/deletes through `/api/session/active` publication
/// from before upstream dispatch until after upstream settlement.
pub struct PlacementMutationGuard<'a> {
    app: &'a App,
    session_id: Option<String>,
}

impl Drop for PlacementMutationGuard<'_> {
    fn drop(&mut self) {
        let mut tracker = self.app.session_placement.lock().unwrap();
        if let Some(ref sid) = self.session_id {
            if let Some(count) = tracker.in_flight.get_mut(sid.as_str()) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    tracker.in_flight.remove(sid.as_str());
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
        tracker.locations.invalidate(session_id);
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
pub struct Inventory {
    pub workspaces: Vec<Workspace>,
    pub connections: HashMap<(String, String), events::Client>,
    pub generation: u64,
    pub status: &'static str,
    pub pending: HashMap<String, CancellationToken>,
    pub released: HashMap<Uuid, String>,
    pub early_cancellations: crate::workspaces::EarlyCancellations,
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
        let mission_bridge = missions::run::new_token();
        let remote_control = crate::remote_control::Manager::new(&data);
        let events = Arc::new(events::Hub::default());
        let integration_catalog = crate::plugin_controls::catalog::CatalogSource::new(
            Some(data.join("integrations-catalog.json")),
            Arc::downgrade(&events),
        );
        let scope = if unrestricted { PathBuf::new() } else { root.clone() };
        native.attach_settings(settings.location.config.clone());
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
            bridge_token: mission_bridge.clone().or_else(crate::automation::new_token),
            human_answer: Default::default(),
            automation_pins: Default::default(),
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
            mission_read_slot: Semaphore::new(1),
            linked_events: Default::default(),
            linked_authority_changed: Notify::new(),
            session_placement: Default::default(),
            session_placement_changed: Notify::new(),
            active_checkout_proofs: Default::default(),
            active_inventory: Default::default(),
            active_cursors: Default::default(),
            mission_bridge,
            mission_control_slot: Semaphore::new(1),
            mission_creations: Default::default(),
            calendar_taken_over: Default::default(),
        }
    }
    pub fn workspace(&self, id: &str) -> Result<Workspace, Error> {
        self.inner.lock().unwrap().workspaces.iter().find(|w| w.id.to_string() == id).cloned().ok_or_else(not_found)
    }
    pub fn any_workspace(&self) -> Option<Workspace> {
        let inner = self.inner.lock().unwrap();
        inner.workspaces.iter().find(|w| w.status == "ready").or_else(|| inner.workspaces.first()).cloned()
    }
    #[cfg(test)]
    pub fn note_session_placement_change(&self, session_id: Option<&str>) {
        let mut tracker = self.session_placement.lock().unwrap();
        PlacementMutationGuard::bump_locked(&mut tracker, session_id);
        drop(tracker);
        self.session_placement_changed.notify_waiters();
    }
    pub(crate) fn session_placement_stream(&self, endpoint: &Arc<crate::opencode::Endpoint>, connected: bool) {
        let mut tracker = self.session_placement.lock().unwrap();
        if connected || tracker.locations.tracks(endpoint) {
            PlacementMutationGuard::bump_locked(&mut tracker, None);
            tracker.locations.source(connected.then_some(endpoint));
            drop(tracker);
            self.active_inventory.reset(endpoint, connected);
            self.session_placement_changed.notify_waiters();
        }
    }

    pub(crate) fn observe_session_location(&self, endpoint: &Arc<crate::opencode::Endpoint>, event: &Value) {
        use crate::opencode::session_placement::Location;

        let kind = event["type"].as_str().unwrap_or_default();
        if !matches!(kind, "session.created" | "session.moved" | "session.deleted") {
            return;
        }
        let data = &event["data"];
        let sid = data["sessionID"]
            .as_str()
            .or_else(|| data["session"]["id"].as_str())
            .or_else(|| data["id"].as_str())
            .filter(|sid| *sid != "global" && crate::opencode::valid_id(sid));
        if kind == "session.created" && sid.is_none() {
            return;
        }
        let mut tracker = self.session_placement.lock().unwrap();
        PlacementMutationGuard::bump_locked(&mut tracker, sid);
        if kind != "session.deleted"
            && let Some(sid) = sid
            && let Some(location) = Location::from_native(&data["location"]).or_else(|| {
                // A move's envelope can name the source; only its payload names the destination.
                (kind == "session.created" && data["location"].is_null())
                    .then(|| Location::from_native(&event["location"]))
                    .flatten()
            })
        {
            tracker.locations.record(endpoint, sid, location, true);
        }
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
        PlacementMutationGuard { app: self, session_id: session_id.map(str::to_owned) }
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
}

/// Internal failures are also kept, with their call site, for `codenomad.inspect`.
#[track_caller]
pub fn error(code: Status, message: &str) -> Error {
    crate::automation::diagnostics::error(code.as_u16(), message, std::panic::Location::caller());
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
    Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true)
}
