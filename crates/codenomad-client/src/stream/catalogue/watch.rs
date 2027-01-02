use super::super::{Backend, Duration, Input, SeqCst, State, runtime, start};
use super::signals::Signals;
use super::{
    AttentionHint, CatalogueChanges, ProviderMoves, QuotaWait, SessionActivityHint,
    SessionActivityKind, SessionCatalogueChanges, pending_observation,
};
use crate::{Wake, bounded, transport::WorkspaceEvent};
use std::{
    collections::{HashSet, VecDeque},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64},
    },
};

static NEXT_WATCH_ID: AtomicU64 = AtomicU64::new(1);

/// One scoped catalogue observer per backend attachment, independent of message recovery.
pub struct CatalogueWatch {
    id: u64,
    pub(super) signals: Arc<Signals>,
    _stop: crate::Sender<()>,
}

impl CatalogueWatch {
    pub fn new(
        backend: Backend,
        wake: Wake,
    ) -> (Self, impl std::future::Future<Output = ()> + 'static) {
        let signals = Arc::new(Signals {
            pending: Mutex::default(),
            providers: Mutex::default(),
            provider_locations: Mutex::default(),
            provider_moves: Mutex::default(),
            mission_catalog: Mutex::default(),
            integrations: Mutex::default(),
            integration_sessions: Mutex::default(),
            stopped: Mutex::default(),
            stats: Mutex::default(),
            attention: Mutex::default(),
            session_activity: Mutex::default(),
            workspace_events: Mutex::default(),
            workspace_stopped: Mutex::default(),
            temporary_folders: Mutex::default(),
            workspace_overflow: AtomicBool::new(false),
            session_favorites: AtomicBool::new(false),
            ui_state: Default::default(),
            quota_waits: Mutex::default(),
            disconnect_notice: AtomicBool::new(false),
            authentication_required: AtomicBool::new(false),
            generation: Default::default(),
            workspace_generation: Default::default(),
            wake,
        });
        let (stop, cancelled) = bounded(1);
        let observer = signals.clone();
        let task = async move {
            let (out, events) = bounded(2);
            let mut epoch = 0;
            let mut delay = 250;
            'watch: while !cancelled.is_closed() {
                epoch += 1;
                let state = Arc::new(State {
                    catalogue: Some(observer.clone()),
                    ..State::default()
                });
                start(backend.clone(), epoch, out.clone(), state.clone());
                let expired = futures_lite::future::race(
                    async {
                        while let Ok(event) = events.recv().await {
                            match event {
                                Input::Opened(_) => delay = 250,
                                Input::AuthenticationRequired(_) => return true,
                                Input::Closed(_) => break,
                                _ => {}
                            }
                        }
                        false
                    },
                    async {
                        let _ = cancelled.recv().await;
                        false
                    },
                )
                .await;
                state.cancel();
                observer.disconnected();
                if expired {
                    observer.authentication_required.store(true, SeqCst);
                    (observer.wake)();
                    break 'watch;
                }
                futures_lite::future::race(runtime::sleep(Duration::from_millis(delay)), async {
                    let _ = cancelled.recv().await;
                })
                .await;
                delay = (delay * 2).min(4000);
            }
        };
        let id = NEXT_WATCH_ID.fetch_add(1, SeqCst);
        (
            Self {
                id,
                signals,
                _stop: stop,
            },
            task,
        )
    }

    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn take_authentication_required(&self) -> bool {
        self.signals.authentication_required.swap(false, SeqCst)
    }

    pub fn take_disconnect(&self) -> bool {
        self.signals.disconnect_notice.swap(false, SeqCst)
    }

    pub fn take(&self) -> CatalogueChanges {
        std::mem::take(&mut *self.signals.pending.lock().unwrap())
    }

    pub fn take_temporary_folders(&self) -> Option<Vec<String>> {
        self.signals.temporary_folders.lock().unwrap().take()
    }

    pub fn take_session_favorites_changed(&self) -> bool {
        self.signals.session_favorites.swap(false, SeqCst)
    }

    /// Read from the watch each time, so that it goes away with its server.
    pub fn quota_wait(&self, session: &str) -> Option<QuotaWait> {
        self.signals
            .quota_waits
            .lock()
            .unwrap()
            .0
            .get(session)
            .cloned()
    }

    pub fn take_quota_waits_changed(&self) -> bool {
        std::mem::take(&mut self.signals.quota_waits.lock().unwrap().1)
    }

    pub fn take_ui_state_changed(&self) -> bool {
        self.signals.ui_state.swap(false, SeqCst)
    }

    pub fn is_offline(&self) -> bool {
        let generation = self.signals.workspace_generation.load(SeqCst);
        generation > 0 && generation % 2 == 0
    }

    pub fn take_workspace_events(&self) -> (u64, bool, VecDeque<WorkspaceEvent>) {
        let generation = self.signals.workspace_generation.load(SeqCst);
        let overflow = self.signals.workspace_overflow.swap(false, SeqCst);
        let mut events = VecDeque::new();
        let mut stopped_ids = HashSet::new();
        for (workspace_id, (deleted, temporary_retained)) in
            self.signals.workspace_stopped.lock().unwrap().drain()
        {
            stopped_ids.insert(workspace_id.clone());
            events.push_back(WorkspaceEvent::Stopped {
                workspace_id,
                deleted,
                temporary_retained,
            });
        }
        for event in self.signals.workspace_events.lock().unwrap().drain() {
            let superseded = match &event {
                WorkspaceEvent::NativeFilesystemChanged { workspace_id }
                | WorkspaceEvent::FilesChanged { workspace_id, .. }
                | WorkspaceEvent::WorktreesChanged { workspace_id }
                | WorkspaceEvent::SessionMoved { workspace_id, .. }
                | WorkspaceEvent::ServicesConfigChanged { workspace_id }
                | WorkspaceEvent::ShellExited { workspace_id }
                | WorkspaceEvent::SessionJobsChanged { workspace_id, .. }
                | WorkspaceEvent::IntegrationsChanged { workspace_id, .. }
                | WorkspaceEvent::NativeStreamStatus { workspace_id, .. }
                | WorkspaceEvent::Stopped { workspace_id, .. } => {
                    stopped_ids.contains(workspace_id)
                }
                WorkspaceEvent::PluginsChanged { workspace_id, .. }
                | WorkspaceEvent::McpStatusChanged { workspace_id } => workspace_id
                    .as_ref()
                    .is_some_and(|id| stopped_ids.contains(id)),
                _ => false,
            };
            if !superseded {
                events.push_back(event);
            }
        }
        (generation, overflow, events)
    }

    pub fn take_attention(&self) -> (u64, VecDeque<AttentionHint>) {
        (
            self.signals.generation.load(SeqCst),
            std::mem::take(&mut *self.signals.attention.lock().unwrap()),
        )
    }

    pub fn generation(&self) -> u64 {
        self.signals.generation.load(SeqCst)
    }

    pub fn take_session_activity(&self) -> (u64, VecDeque<SessionActivityHint>) {
        let generation = self.signals.generation.load(SeqCst);
        let (mut hints, overflowed) =
            std::mem::take(&mut *self.signals.session_activity.lock().unwrap());
        if overflowed {
            hints.push_front(SessionActivityHint {
                workspace: String::new(),
                session: String::new(),
                kind: SessionActivityKind::ActivityOverflow,
                observed: pending_observation(),
                directory: None,
                updated: None,
            });
        }
        (generation, hints)
    }

    pub fn take_provider_changes(&self) -> (CatalogueChanges, CatalogueChanges, u64) {
        (
            std::mem::take(&mut *self.signals.providers.lock().unwrap()),
            std::mem::take(&mut *self.signals.stopped.lock().unwrap()),
            self.signals.generation.load(SeqCst),
        )
    }

    pub fn take_mission_catalog_changes(&self) -> CatalogueChanges {
        std::mem::take(&mut *self.signals.mission_catalog.lock().unwrap())
    }

    pub fn take_provider_location_changes(&self) -> CatalogueChanges {
        std::mem::take(&mut *self.signals.provider_locations.lock().unwrap())
    }

    pub fn take_provider_moves(&self) -> ProviderMoves {
        std::mem::take(&mut *self.signals.provider_moves.lock().unwrap())
    }

    pub fn native_connected(&self, workspace: &str) -> Option<bool> {
        self.signals
            .stats
            .lock()
            .unwrap()
            .status
            .get(workspace)
            .map(|(connected, _)| *connected)
    }

    pub fn take_integration_changes(&self) -> (CatalogueChanges, SessionCatalogueChanges) {
        (
            std::mem::take(&mut *self.signals.integrations.lock().unwrap()),
            std::mem::take(&mut *self.signals.integration_sessions.lock().unwrap()),
        )
    }

    pub fn take_stats_changes(
        &self,
        workspace: Option<&str>,
    ) -> ([CatalogueChanges; 2], Option<(bool, Option<u64>)>) {
        let mut stats = self.signals.stats.lock().unwrap();
        (
            std::mem::take(&mut stats.hints),
            workspace.and_then(|id| stats.status.get(id).copied()),
        )
    }
}
