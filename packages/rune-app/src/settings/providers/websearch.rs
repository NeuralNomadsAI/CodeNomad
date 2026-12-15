use super::{
    Target,
    polled_section::PolledSection,
    write_barrier::{self, Domain},
};
use crate::{platform, strings::t};
use codenomad_client::settings::websearch::{self, Scope, SearchIntegration, Selection, Snapshot};
use rune::{TextEdit, Waker};

mod view;
pub(super) use view::{KeyField, view};

#[derive(Clone, Copy, PartialEq, Eq)]
enum WriteKind {
    Connect,
    Other,
}

struct OwnedWrite {
    base: String,
    id: u64,
    kind: WriteKind,
}

enum WriteOp {
    Connect {
        integration_id: String,
        key: Box<TextEdit>,
    },
    Remove {
        credential_id: String,
    },
    SaveScope {
        scope: Scope,
        selection: Selection,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Provider,
    Scope(Scope),
}

pub(super) struct WebSearch {
    poll: PolledSection<Option<Snapshot>>,
    owned_write: Option<OwnedWrite>,
    snapshot: Option<Snapshot>,
    selected_id: String,
    active_id: String,
    wipe_external_key: bool,
    open_picker: Option<Picker>,
    global_info_open: bool,
}

impl Default for WebSearch {
    fn default() -> Self {
        Self {
            poll: PolledSection::new(Domain::WebSearch),
            owned_write: None,
            snapshot: None,
            selected_id: String::new(),
            active_id: String::new(),
            wipe_external_key: false,
            open_picker: None,
            global_info_open: false,
        }
    }
}

impl WebSearch {
    pub fn toggle(&mut self) {
        self.open_picker = None;
        let (snapshot, open_picker, owned_write, selected_id, active_id, wipe_external_key) = (
            &mut self.snapshot,
            &mut self.open_picker,
            &mut self.owned_write,
            &mut self.selected_id,
            &mut self.active_id,
            &mut self.wipe_external_key,
        );
        self.poll.toggle(|| {
            *snapshot = None;
            *open_picker = None;
            *owned_write = None;
            selected_id.clear();
            active_id.clear();
            *wipe_external_key = true;
        });
    }

    pub fn suspend(&mut self) -> bool {
        let changed = self.poll.has_active_state()
            || self.snapshot.is_some()
            || self.open_picker.is_some()
            || !self.selected_id.is_empty()
            || !self.active_id.is_empty();
        self.poll.suspend();
        self.reset_domain_state();
        changed
    }

    pub fn take_wipe_key(&mut self) -> bool {
        std::mem::take(&mut self.wipe_external_key)
    }

    fn reset_domain_state(&mut self) {
        self.snapshot = None;
        self.open_picker = None;
        self.owned_write = None;
        self.selected_id.clear();
        self.active_id.clear();
        self.wipe_external_key = true;
    }

    fn drain_owned_write(&mut self) -> bool {
        let Some(owned) = &self.owned_write else {
            return false;
        };
        let Some(ok) = write_barrier::settled_status(Domain::WebSearch, &owned.base, owned.id)
        else {
            return false;
        };
        let owned = self.owned_write.take().unwrap();
        if ok && owned.kind == WriteKind::Connect {
            self.active_id.clear();
            self.wipe_external_key = true;
        }
        true
    }

    pub fn cancel_key_entry(&mut self) -> bool {
        self.wipe_external_key = false;
        !std::mem::take(&mut self.active_id).is_empty()
    }

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub fn matches_scope(&self, target: &Target) -> bool {
        self.poll.matches_scope(target)
    }

    pub fn poll(&mut self, target: Option<&Target>, wake: Option<&Waker>) -> bool {
        let Some((target, wake)) = target.zip(wake).filter(|(target, _)| target.online()) else {
            let changed = self.poll.go_offline(self.snapshot.is_some());
            self.reset_domain_state();
            return changed;
        };

        let mut changed = self.drain_owned_write();
        let has_snapshot = self.snapshot.is_some();
        let step = self
            .poll
            .step_online(target, wake, has_snapshot, has_snapshot);
        changed |= step.changed;
        if step.reset {
            self.reset_domain_state();
        }
        if step.location_changed {
            self.open_picker = None;
            self.active_id.clear();
            self.wipe_external_key = true;
        }
        if let Some(result) = step.outcome {
            let confirmed = match result {
                Some(snapshot) => {
                    #[cfg(mobile)]
                    self.poll.clear_unconfirmed(target);
                    let moved = self.snapshot.as_ref().is_some_and(|previous| {
                        !codenomad_client::same_server_path(
                            &previous.directory,
                            &snapshot.directory,
                        )
                    });
                    self.snapshot = Some(snapshot);
                    if !self.active_id.is_empty() && (moved || self.active_integration().is_none())
                    {
                        self.active_id.clear();
                        self.wipe_external_key = true;
                    }
                    true
                }
                None => false,
            };
            self.poll.finish_read(confirmed);
        }
        if step.needs_read {
            self.spawn_read(target, wake);
        }
        changed
    }

    fn busy(&self) -> bool {
        self.poll.busy()
    }

    fn mutations_disabled(&self) -> bool {
        self.poll.mutations_disabled()
    }

    fn spawn_read(&mut self, target: &Target, wake: &Waker) {
        let (cancelled, out) = self.poll.start_read();
        let (backend, workspace, session, wake) = (
            target.backend.clone(),
            target.workspace.clone(),
            target.session.clone(),
            wake.clone(),
        );
        platform::spawn(async move {
            if let Some(result) = platform::reads::cancellable(
                &cancelled,
                websearch::load(&backend, &workspace, session.as_deref()),
            )
            .await
                && out.send(result.ok()).await.is_ok()
            {
                wake();
            }
        });
    }

    fn request_refresh(&mut self) {
        self.poll.request_refresh();
    }

    fn start_write(&mut self, kind: WriteKind, op: WriteOp) {
        if self.mutations_disabled() {
            return;
        }
        let Some(directory) = self.snapshot.as_ref().map(|s| s.directory.clone()) else {
            return;
        };
        let Some((live, guard)) = self.poll.try_begin_write() else {
            return;
        };
        self.open_picker = None;
        self.owned_write = Some(OwnedWrite {
            base: live.backend.base.clone(),
            id: guard.id(),
            kind,
        });
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            #[cfg(mobile)]
            if crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                .await
                .is_err()
            {
                guard.finish(false);
                return;
            }
            let ok = match op {
                WriteOp::Connect {
                    integration_id,
                    key,
                } => websearch::connect_key(
                    &live.backend,
                    &live.workspace,
                    &directory,
                    &integration_id,
                    &key.text,
                )
                .await
                .is_ok(),
                WriteOp::Remove { credential_id } => websearch::remove_credential(
                    &live.backend,
                    &live.workspace,
                    &directory,
                    &credential_id,
                )
                .await
                .is_ok(),
                WriteOp::SaveScope { scope, selection } => websearch::save_default(
                    &live.backend,
                    &live.workspace,
                    &directory,
                    scope,
                    &selection,
                )
                .await
                .is_ok(),
            };
            guard.finish(ok);
        });
    }

    fn connect(&mut self, integration_id: String, key: TextEdit) {
        if key.text.trim().is_empty()
            || !self
                .active_integration()
                .is_some_and(|active| active.id == integration_id)
        {
            return;
        }
        self.start_write(
            WriteKind::Connect,
            WriteOp::Connect {
                integration_id,
                key: Box::new(key),
            },
        );
    }

    fn remove(&mut self, credential_id: String) {
        self.start_write(WriteKind::Other, WriteOp::Remove { credential_id });
    }

    fn save_scope(&mut self, scope: Scope, selection: Selection) {
        self.start_write(WriteKind::Other, WriteOp::SaveScope { scope, selection });
    }

    fn selected_integration(&self) -> Option<&SearchIntegration> {
        let integrations = &self.snapshot.as_ref()?.integrations;
        integrations
            .iter()
            .find(|item| item.id == self.selected_id)
            .or_else(|| integrations.first())
    }

    fn active_integration(&self) -> Option<&SearchIntegration> {
        let snapshot = self.snapshot.as_ref()?;
        snapshot.defaults.as_ref()?;
        snapshot
            .integrations
            .iter()
            .find(|item| item.id == self.active_id && item.supports_key)
    }

    fn selection_label(&self, selection: &Selection) -> String {
        match selection {
            Selection::Default => t("settings.websearch.default").to_owned(),
            Selection::Off => t("settings.websearch.off").to_owned(),
            Selection::Provider(id) if id == "random" => t("settings.websearch.random").to_owned(),
            Selection::Provider(id) => self
                .snapshot
                .as_ref()
                .and_then(|s| s.providers.iter().find(|p| p.id == *id))
                .map(|p| p.name.clone())
                .unwrap_or_else(|| id.clone()),
        }
    }

    #[cfg(test)]
    pub(super) fn is_expanded(&self) -> bool {
        self.poll.expanded
    }

    #[cfg(test)]
    pub(super) fn has_snapshot(&self) -> bool {
        self.snapshot.is_some()
    }

    #[cfg(test)]
    pub(super) fn is_idle(&self) -> bool {
        self.poll.is_idle()
    }
}
