mod actions;
mod dialog;
mod poll;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(crate) use actions::{
    can_create, can_keep_active, can_keep_tab, create, keep_active, keep_tab,
    queue_close_after_restore, request_close,
};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(in crate::shell::temporary) use actions::{queue_abandon, trigger_reconnect_reconcile};
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use dialog::cancel;
pub(crate) use dialog::{dismiss_for_tab, handle_key, is_open, measure, overlay};
pub(crate) use poll::poll;
#[cfg(all(test, not(target_arch = "wasm32")))]
use {
    codenomad_client::bounded,
    dialog::{choose_discard, choose_keep, close_dialog_open, open_dialog},
    rune_theme_codenomad::shell::temporary_close as theme,
};

use crate::{
    State,
    backend::Backend,
    platform,
    shell::{notifications, status_usage},
    strings::{locale, t},
    workspace::StashedTemporary,
};
use codenomad_client::{
    Receiver,
    temporary_workspaces::{CreatedTemporaryFolder, TemporaryError},
};
use rune_theme_codenomad::catalogue;
use std::rc::Rc;

struct CloseDialog {
    scope: Rc<()>,
    tab_key: String,
    return_focus: Option<String>,
}

struct PendingCreate {
    generation: u64,
    connection_generation: u64,
    backend: Backend,
    rx: Receiver<Result<CreatedTemporaryFolder, TemporaryError>>,
}

struct PendingKeep {
    generation: u64,
    backend: Backend,
    tab_key: String,
    folder: String,
    project_name: Option<String>,
    backend_id: Option<String>,
    server_id: Option<String>,
    close_after: bool,
    rx: Receiver<Result<(), TemporaryError>>,
}

struct PendingDiscard {
    generation: u64,
    stashed: Box<StashedTemporary>,
    quiet: bool,
    rx: Receiver<Result<(), TemporaryError>>,
}

struct PendingReconcile {
    connection_generation: u64,
    epoch: u64,
    backend: Backend,
    rx: Receiver<Result<Vec<String>, TemporaryError>>,
}

struct QueuedAbandon {
    backend: Backend,
    path: String,
    request_id: Option<String>,
}

struct InFlightAbandon {
    backend: Backend,
    path: String,
    request_id: Option<String>,
    rx: Receiver<Result<(), TemporaryError>>,
}

#[derive(Default)]
pub(crate) struct Host {
    dialog: Option<Box<CloseDialog>>,
    viewport: (f32, f32),
    generation: u64,
    reconcile_epoch: u64,
    pending_return_focus: Option<String>,
    creating: Option<Box<PendingCreate>>,
    stale_creates: Vec<PendingCreate>,
    pending_abandons: Vec<QueuedAbandon>,
    in_flight_abandons: Vec<InFlightAbandon>,
    keeping: Option<Box<PendingKeep>>,
    discarding: Option<Box<PendingDiscard>>,
    pending_restore: Option<Box<StashedTemporary>>,
    pending_close_tab: Option<String>,
    stopped_queue: Vec<(String, bool, bool)>,
    pending_temporary_folders: Option<Vec<String>>,
    reconcile_folders: Option<Box<PendingReconcile>>,
}

impl Host {
    pub(crate) fn dismiss_dialog(&mut self) {
        self.dialog = None;
    }

    pub(crate) fn in_flight(&self) -> bool {
        self.creating.is_some()
            || self.keeping.is_some()
            || self.discarding.is_some()
            || self.pending_restore.is_some()
    }

    pub(crate) fn stashed_for_snapshot(&self) -> Option<&StashedTemporary> {
        self.discarding
            .as_deref()
            .map(|pending| pending.stashed.as_ref())
            .or(self.pending_restore.as_deref())
    }

    pub(crate) fn stashed_for_snapshot_mut(&mut self) -> Option<&mut StashedTemporary> {
        self.discarding
            .as_deref_mut()
            .map(|pending| pending.stashed.as_mut())
            .or(self.pending_restore.as_deref_mut())
    }

    pub(crate) fn take_stopped(&mut self, workspace_id: &str) -> Option<Box<StashedTemporary>> {
        if self.stashed_for_snapshot()?.project.id != workspace_id {
            return None;
        }
        self.discarding
            .take()
            .map(|pending| pending.stashed)
            .or_else(|| self.pending_restore.take())
    }

    #[cfg(test)]
    pub(crate) fn fixture_stash(&mut self, stashed: StashedTemporary) {
        self.pending_restore = Some(Box::new(stashed));
    }

    pub(crate) fn cancel_for_auth(&mut self) {
        self.dialog = None;
        if let Some(pending) = self.creating.take()
            && self.stale_creates.len() < 8
        {
            self.stale_creates.push(*pending);
        }
        self.keeping = None;
        self.pending_close_tab = None;
        self.stopped_queue.clear();
        self.pending_temporary_folders = None;
        self.reconcile_folders = None;
        self.pending_return_focus = None;
        self.generation = self.generation.wrapping_add(1);
        self.reconcile_epoch = self.reconcile_epoch.wrapping_add(1);
        if let Some(pending) = self.discarding.take() {
            self.pending_restore = Some(pending.stashed);
        }
    }

    pub(crate) fn queue_stopped(
        &mut self,
        workspace_id: String,
        deleted: bool,
        temporary_retained: bool,
    ) {
        if let Some(existing) = self
            .stopped_queue
            .iter_mut()
            .find(|(id, _, _)| id == &workspace_id)
        {
            existing.1 = deleted;
            existing.2 = temporary_retained;
        } else if self.stopped_queue.len() < 128 {
            self.stopped_queue
                .push((workspace_id, deleted, temporary_retained));
        }
    }

    pub(crate) fn queue_temporary_folders(&mut self, folders: Vec<String>) {
        self.pending_temporary_folders = Some(folders);
    }

    pub(crate) fn bump_reconcile_epoch(&mut self) {
        self.reconcile_epoch = self.reconcile_epoch.wrapping_add(1);
    }

    pub(crate) fn supports_temporary(&self, s: &State) -> bool {
        supports_temporary(s)
    }

    pub(crate) fn can_create(&self, s: &State) -> bool {
        actions::can_create(s)
    }

    pub(crate) const fn create_fn(&self) -> fn(&mut State, &mut rune::Tx) -> bool {
        actions::create
    }

    pub(crate) const fn queue_abandon_fn(&self) -> fn(&mut State, Backend, String, Option<String>) {
        actions::queue_abandon
    }

    pub(crate) const fn trigger_reconnect_reconcile_fn(&self) -> fn(&mut State) {
        actions::trigger_reconnect_reconcile
    }
}

pub(crate) fn base_name() -> String {
    let now = platform::storage::unix_millis() as f64;
    let lang = locale();
    let stamp =
        status_usage::date::short_local(now, crate::strings::format_locale()).unwrap_or_default();
    if stamp.is_empty() {
        catalogue::message(lang, "instanceTab.temporary.title")
            .unwrap_or("Temporary")
            .to_owned()
    } else {
        catalogue::format(lang, "temporaryInstance.name", &[("time", &stamp)])
    }
}

pub(crate) fn localized_error(err: &TemporaryError) -> String {
    match err.code() {
        Some("temporary_running") => t("temporaryInstance.error.running").to_owned(),
        Some("temporary_open_elsewhere") => t("temporaryInstance.error.openElsewhere").to_owned(),
        Some("temporary_not_temporary" | "temporary_not_found") => {
            t("temporaryInstance.error.notTemporary").to_owned()
        }
        _ => err
            .message()
            .filter(|msg| !msg.trim().is_empty() && !matches!(err, TemporaryError::Other(_)))
            .map(str::to_owned)
            .unwrap_or_else(|| t("rune.open_error").to_owned()),
    }
}

fn emit_temporary_error(s: &mut State, title_key: &'static str, err: &TemporaryError) {
    notifications::emit_outcome(
        s,
        notifications::Category::Projects,
        Some(t(title_key).to_owned()),
        localized_error(err),
        true,
    );
}

/// The server of the tab on screen is the one that creates and owns its temporary folders.
fn supports_temporary(s: &State) -> bool {
    s.screen
        .launcher()
        .and_then(|l| l.connection.as_ref())
        .is_some_and(|backend| backend.client.supports("temporary-workspaces"))
}

pub(in crate::shell) fn bump_reconcile_epoch(s: &mut State) {
    s.temporary.bump_reconcile_epoch();
}

pub(crate) fn set_pending_return_focus(s: &mut State, target: Option<String>) {
    s.temporary.pending_return_focus = target;
}

pub(crate) fn clear_pending_return_focus(s: &mut State) {
    s.temporary.pending_return_focus = None;
}
