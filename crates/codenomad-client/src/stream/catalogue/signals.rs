use super::super::SeqCst;
use super::queue::WorkspaceEventQueue;
use super::{
    AttentionHint, CatalogueChanges, ProviderMoves, QuotaWaits, SessionActivityHint,
    SessionCatalogueChanges,
};
use crate::Wake;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64},
    },
};

pub(in crate::stream) struct Signals {
    pub(super) pending: Mutex<CatalogueChanges>,
    pub(super) providers: Mutex<CatalogueChanges>,
    pub(super) provider_locations: Mutex<CatalogueChanges>,
    pub(super) provider_moves: Mutex<ProviderMoves>,
    pub(super) mission_catalog: Mutex<CatalogueChanges>,
    pub(super) integrations: Mutex<CatalogueChanges>,
    pub(super) integration_sessions: Mutex<SessionCatalogueChanges>,
    pub(super) stopped: Mutex<CatalogueChanges>,
    pub(super) stats: Mutex<StatsChanges>,
    pub(super) attention: Mutex<VecDeque<AttentionHint>>,
    pub(super) session_activity: Mutex<(VecDeque<SessionActivityHint>, bool)>,
    pub(super) workspace_events: Mutex<WorkspaceEventQueue>,
    pub(super) workspace_stopped: Mutex<HashMap<String, (bool, bool)>>,
    pub(super) temporary_folders: Mutex<Option<Vec<String>>>,
    pub(super) workspace_overflow: AtomicBool,
    pub(super) session_favorites: AtomicBool,
    pub(super) ui_state: AtomicBool,
    /// The last set announced, and whether it changed since the app last asked.
    pub(super) quota_waits: Mutex<(QuotaWaits, bool)>,
    pub(super) disconnect_notice: AtomicBool,
    pub(super) authentication_required: AtomicBool,
    pub(super) wake: Wake,
    pub(super) generation: AtomicU64,
    pub(super) workspace_generation: AtomicU64,
}

#[derive(Default)]
pub(super) struct StatsChanges {
    pub(super) hints: [CatalogueChanges; 2],
    pub(super) status: HashMap<String, (bool, Option<u64>)>,
}

impl Signals {
    pub(in crate::stream) fn invalidate_all(&self) {
        let workspace = !self.workspace_overflow.swap(true, SeqCst);
        let favorites = !self.session_favorites.swap(true, SeqCst);
        let ui_state = !self.ui_state.swap(true, SeqCst);
        let activity = {
            let mut activity = self.session_activity.lock().unwrap();
            let was = activity.1;
            activity.1 = true;
            !was
        };
        if self.mark(&self.pending, None)
            | self.mark(&self.providers, None)
            | self.mark(&self.provider_locations, None)
            | self.mark(&self.mission_catalog, None)
            | self.mark(&self.integrations, None)
            | mark_session_changes(&mut self.integration_sessions.lock().unwrap(), None)
            | workspace
            | favorites
            | ui_state
            | activity
        {
            (self.wake)();
        }
    }

    pub(in crate::stream) fn reconnected(&self) {
        self.mark(&self.pending, None);
        self.mark(&self.providers, None);
        self.mark(&self.provider_locations, None);
        self.mark(&self.mission_catalog, None);
        self.mark(&self.integrations, None);
        mark_session_changes(&mut self.integration_sessions.lock().unwrap(), None);
        self.session_favorites.store(true, SeqCst);
        self.ui_state.store(true, SeqCst);
        self.generation.fetch_add(1, SeqCst);
        let _ = self
            .workspace_generation
            .try_update(SeqCst, SeqCst, |generation| {
                Some(if generation % 2 == 0 {
                    generation + 1
                } else {
                    generation + 2
                })
            });
        (self.wake)();
    }

    pub(super) fn disconnected(&self) {
        self.attention.lock().unwrap().clear();
        // Announced again to the next connection.
        *self.quota_waits.lock().unwrap() = (QuotaWaits::new(), true);
        let mut activity = self.session_activity.lock().unwrap();
        activity.0.clear();
        activity.1 = false;
        drop(activity);
        self.workspace_events.lock().unwrap().clear();
        *self.temporary_folders.lock().unwrap() = None;
        *self.stats.lock().unwrap() = StatsChanges::default();
        let gen_changed = self
            .generation
            .try_update(SeqCst, SeqCst, |generation| {
                (generation % 2 == 1).then_some(generation + 1)
            })
            .is_ok();
        let ws_changed = self
            .workspace_generation
            .try_update(SeqCst, SeqCst, |generation| {
                if generation == 0 {
                    Some(2)
                } else if generation % 2 == 1 {
                    Some(generation + 1)
                } else {
                    None
                }
            })
            .is_ok();
        let disconnect_notified = !self.disconnect_notice.swap(true, SeqCst);
        if gen_changed || ws_changed || disconnect_notified {
            (self.wake)();
        }
    }

    pub(super) fn mark(&self, lane: &Mutex<CatalogueChanges>, workspace: Option<&str>) -> bool {
        mark_changes(&mut lane.lock().unwrap(), workspace)
    }

    pub(super) fn mark_provider_move(&self, workspace: &str, session: &str) -> bool {
        let mut moves = self.provider_moves.lock().unwrap();
        match &mut *moves {
            ProviderMoves::All => false,
            ProviderMoves::None => {
                *moves = ProviderMoves::Sessions(vec![(workspace.to_owned(), session.to_owned())]);
                true
            }
            ProviderMoves::Sessions(entries) => {
                if entries
                    .iter()
                    .any(|(ws, ses)| ws == workspace && (ses.is_empty() || ses == session))
                {
                    return false;
                }
                if entries.len() >= 128 {
                    *moves = ProviderMoves::All;
                    return true;
                }
                entries.push((workspace.to_owned(), session.to_owned()));
                true
            }
        }
    }
}

pub(super) fn mark_changes(pending: &mut CatalogueChanges, workspace: Option<&str>) -> bool {
    match (&mut *pending, workspace) {
        (CatalogueChanges::All, _) => false,
        (_, None) => {
            *pending = CatalogueChanges::All;
            true
        }
        (CatalogueChanges::None, Some(id)) => {
            *pending = CatalogueChanges::Workspaces(HashSet::from([id.to_owned()]));
            true
        }
        (CatalogueChanges::Workspaces(ids), Some(id)) if ids.len() < 128 => {
            ids.insert(id.to_owned())
        }
        (CatalogueChanges::Workspaces(_), Some(_)) => {
            *pending = CatalogueChanges::All;
            true
        }
    }
}

pub(super) fn mark_session_changes(
    pending: &mut SessionCatalogueChanges,
    target: Option<(&str, &str)>,
) -> bool {
    match (&mut *pending, target) {
        (SessionCatalogueChanges::All, _) => false,
        (_, None) => {
            *pending = SessionCatalogueChanges::All;
            true
        }
        (SessionCatalogueChanges::None, Some((ws, ses))) => {
            *pending =
                SessionCatalogueChanges::Sessions(HashSet::from([(ws.to_owned(), ses.to_owned())]));
            true
        }
        (SessionCatalogueChanges::Sessions(pairs), Some((ws, ses))) if pairs.len() < 128 => {
            pairs.insert((ws.to_owned(), ses.to_owned()))
        }
        (SessionCatalogueChanges::Sessions(_), Some(_)) => {
            *pending = SessionCatalogueChanges::All;
            true
        }
    }
}
