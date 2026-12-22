//! Lightweight per-backend `CatalogueWatch` registry for open tabs on non-active servers.
//! Each watch attaches to its backend's existing `Http.sse_hub()` without opening an extra
//! SSE socket, keeping background child-session markers and notifications live across servers.
use super::idle_markers::same_backend_authority;
use super::{Backend, Entry, State, Tab, Ui};
use codenomad_client::stream::{AttentionHint, CatalogueWatch, SessionActivityHint};
use std::collections::VecDeque;

struct BackgroundWatch {
    backend: Backend,
    /// `None` after `authentication_required` so an expired connection is not respawned in a
    /// loop until a fresh connection replaces it.
    watch: Option<CatalogueWatch>,
}

#[derive(Default)]
pub(in crate::workspace::state) struct BackgroundWatches {
    watches: Vec<BackgroundWatch>,
}

impl BackgroundWatches {
    pub(super) fn sync(&mut self, entries: &[Entry], s: &State) {
        #[cfg(target_arch = "wasm32")]
        if crate::platform::pairing::required(s) {
            self.watches.clear();
            return;
        }
        let Some(launcher_conn) = s.screen.launcher().and_then(|l| {
            (!l.authentication_required)
                .then(|| l.catalogue_watch.as_ref().and(l.connection.as_ref()))
                .flatten()
        }) else {
            self.watches.clear();
            return;
        };
        let mut needed: Vec<Backend> = Vec::new();
        for entry in entries {
            if !matches!(entry.saved, Tab::Workspace(_)) {
                continue;
            }
            let Some(binding) = entry.binding.as_ref() else {
                continue;
            };
            if binding.client.attestation_revoked()
                || binding.client.server_identity_mismatch()
                || same_backend_authority(binding, launcher_conn)
            {
                continue;
            }
            if !needed
                .iter()
                .any(|existing| same_backend_authority(existing, binding))
            {
                needed.push(Backend {
                    workspace: String::new(),
                    session: String::new(),
                    ..binding.clone()
                });
            }
        }
        self.watches.retain_mut(|item| {
            let still_needed = needed
                .iter()
                .any(|binding| same_backend_authority(&item.backend, binding));
            if !still_needed {
                return false;
            }
            if item
                .watch
                .as_ref()
                .is_some_and(CatalogueWatch::take_authentication_required)
            {
                item.watch = None;
            }
            true
        });
        for backend in needed {
            if self
                .watches
                .iter()
                .any(|item| same_backend_authority(&item.backend, &backend))
            {
                continue;
            }
            let (watch, task) = CatalogueWatch::new(backend.clone(), s.wake.clone());
            crate::platform::spawn(task);
            self.watches.push(BackgroundWatch {
                backend,
                watch: Some(watch),
            });
        }
    }

    pub(super) fn take_session_activity(
        &self,
    ) -> Vec<(Backend, u64, u64, VecDeque<SessionActivityHint>)> {
        self.watches
            .iter()
            .filter_map(|item| {
                let watch = item.watch.as_ref()?;
                let (generation, hints) = watch.take_session_activity();
                Some((item.backend.clone(), watch.id(), generation, hints))
            })
            .collect()
    }

    pub(super) fn take_attention(&self) -> Vec<(Backend, u64, u64, VecDeque<AttentionHint>)> {
        self.watches
            .iter()
            .filter_map(|item| {
                let watch = item.watch.as_ref()?;
                let (generation, hints) = watch.take_attention();
                Some((item.backend.clone(), watch.id(), generation, hints))
            })
            .collect()
    }

    pub(super) fn watches_backend(&self, backend: &Backend) -> bool {
        self.watches
            .iter()
            .any(|item| item.watch.is_some() && same_backend_authority(&item.backend, backend))
    }

    pub(super) fn auth_expired(&self, backend: &Backend) -> bool {
        self.watches
            .iter()
            .any(|item| item.watch.is_none() && same_backend_authority(&item.backend, backend))
    }

    #[cfg(test)]
    pub(in crate::workspace::state) fn len(&self) -> usize {
        self.watches.len()
    }
}

pub(in crate::workspace::state) fn backend_has_watch_in(
    s: &State,
    ui: Option<&Ui>,
    backend: &Backend,
) -> bool {
    let launcher_watches = s.screen.launcher().is_some_and(|l| {
        !l.authentication_required
            && l.catalogue_watch.is_some()
            && l.connection
                .as_ref()
                .is_some_and(|conn| same_backend_authority(conn, backend))
    });
    launcher_watches || ui.is_some_and(|ui| ui.background_watches.watches_backend(backend))
}

impl Ui {
    pub(crate) fn watches_backend(&self, s: &State, backend: &Backend) -> bool {
        backend_has_watch_in(s, Some(self), backend)
    }
}

pub(crate) fn backend_has_watch(s: &State, backend: &Backend) -> bool {
    backend_has_watch_in(s, s.workspace.as_ref(), backend)
}

pub(crate) fn take_background_attention(
    s: &State,
) -> Vec<(Backend, u64, u64, VecDeque<AttentionHint>)> {
    s.workspace
        .as_ref()
        .map_or_else(Vec::new, |ui| ui.background_watches.take_attention())
}
