use super::{ActionError, Actions, ErrorMessage, PartTarget, ReturnFocus, Window, menu};
#[cfg(test)]
use super::{Job, PruneConfirmation};
use crate::{Phase, State, backend::Backend, history::Row};
use codenomad_client::Sender;
#[cfg(test)]
use codenomad_client::{bounded, message_actions::PrunePreview};
use std::rc::{Rc, Weak};

impl Actions {
    pub(crate) fn track_revert_read(&mut self, cancel: Sender<()>) {
        self.cancel_revert_read();
        self.revert_read = Some(cancel);
    }

    pub(crate) fn cancel_revert_read(&mut self) {
        if let Some(cancel) = self.revert_read.take() {
            cancel.close();
        }
    }

    pub(in crate::chat) fn suspend(&mut self) {
        self.cancel_actions();
    }

    fn cancel_actions(&mut self) {
        self.cancel_revert_read();
        menu::close(self);
        self.speech.stop();
        if let Some(job) = &mut self.job {
            job.cancel.close();
            job.scope = Weak::new();
        }
    }
    pub(crate) fn seed_backend(&mut self, backend: Backend) {
        if !self.backend.as_ref().is_some_and(|old| {
            old.base == backend.base
                && old.workspace == backend.workspace
                && old.session == backend.session
                && old.client.same_connection(&backend.client)
                && old.session_directory == backend.session_directory
        }) {
            *self = Self {
                backend: Some(backend),
                ..Self::default()
            };
        }
    }

    pub(in crate::chat) fn bind(&mut self, backend: Backend) {
        if !self.backend.as_ref().is_some_and(|old| {
            old.workspace == backend.workspace
                && old.session == backend.session
                && old.client.same_connection(&backend.client)
                && old.session_directory == backend.session_directory
        }) {
            *self = Self {
                backend: Some(backend),
                ..Self::default()
            };
        }
        self.refresh();
    }

    pub(in crate::chat) fn refresh(&mut self) {
        // A detached reader keeps its page across reconnect without another sync.
        if self.boundary_confirmed
            && let Window::Admitted(len, last) = &mut self.window
        {
            self.window = Window::Rechecking(*len, std::mem::take(last));
        }
        self.boundary_confirmed = false;
        self.refresh_boundary = true;
        self.retried_boundary = false;
        self.retry = None;
    }

    pub(in crate::chat) fn offline(&mut self) {
        self.cancel_actions();
        if !self.boundary_confirmed && matches!(self.window, Window::Admitted(..)) {
            self.window = Window::Unverified;
        }
        self.refresh();
        self.read = None;
        self.refresh_boundary = false;
        self.unheard = true;
    }

    pub(crate) fn invalidate_boundary(&mut self) {
        self.window = Window::Invalidated;
        self.refresh();
    }

    pub(crate) fn can_restore(&self) -> bool {
        self.confirmed_revert().is_some()
    }

    pub(crate) fn confirmed_revert(&self) -> Option<&str> {
        self.boundary.as_deref().filter(|_| self.boundary_confirmed)
    }

    pub(in crate::chat) fn has_restore(&self) -> bool {
        self.boundary.is_some()
    }

    pub(super) fn confirm_boundary(&mut self, boundary: Option<String>) {
        // A window admitted since invalidation can precede this epoch's first receipt.
        let changed = self.boundary != boundary;
        self.window = match std::mem::take(&mut self.window) {
            Window::Rechecking(len, last) if !changed => Window::Admitted(len, last),
            Window::Admitted(..) if self.boundary_confirmed && changed => Window::Unverified,
            Window::Rechecking(..) | Window::Invalidated => Window::Unverified,
            window => window,
        };
        self.boundary = boundary;
        self.boundary_confirmed = true;
    }

    pub(crate) fn confirm_revert(&mut self, boundary: Option<String>) {
        if self.backend.is_some() {
            // A native event or another writer can overtake the HTTP receipt.
            self.invalidate_boundary();
        } else {
            self.confirm_boundary(boundary);
        }
    }

    pub(crate) fn backend(&self) -> Option<&Backend> {
        self.backend.as_ref()
    }

    pub(in crate::chat) fn has_open_menu(&self, id: &str) -> bool {
        matches!(&self.open_menu, Some(menu::Target::Message { segment, .. }) if segment == id)
    }

    pub(in crate::chat) fn set_error(
        &mut self,
        scope: &Rc<()>,
        title: &'static str,
        message: &'static str,
        return_focus: Option<ReturnFocus>,
    ) {
        self.push_error(ActionError {
            scope: Rc::downgrade(scope),
            title,
            message: ErrorMessage::Key(message),
            return_focus,
        });
    }

    pub(crate) fn report_session_prune_error(
        &mut self,
        scope: &Rc<()>,
        title: &'static str,
        message: String,
        return_focus: Option<String>,
    ) {
        self.push_error(ActionError {
            scope: Rc::downgrade(scope),
            title,
            message: ErrorMessage::Text(message),
            return_focus: return_focus.map(ReturnFocus::Control),
        });
    }

    fn push_error(&mut self, error: ActionError) {
        self.errors
            .retain(|pending| pending.scope.ptr_eq(&error.scope));
        self.errors.push_back(error);
    }

    pub(in crate::chat) fn pruning(&self, id: &str) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| job.pruning_turns.iter().any(|target| target == id))
    }

    pub(in crate::chat) fn pruning_target(&self, target: &PartTarget) -> bool {
        self.job
            .as_ref()
            .is_some_and(|job| job.pruning_parts.iter().any(|item| item == target))
    }

    pub(in crate::chat) fn pruning_group(&self, key: &str) -> bool {
        self.job.as_ref().is_some_and(|job| {
            !job.pruning_parts.is_empty()
                && matches!(&job.return_focus, Some(ReturnFocus::Control(control)) if control == key)
        })
    }

    pub(in crate::chat) fn boundary(&self) -> Option<&str> {
        self.boundary.as_deref()
    }

    pub(crate) fn admit_window(&mut self, rows: &[Row]) {
        self.window = rows.last().map_or(Window::Unverified, |last| {
            Window::Admitted(rows.len(), last.id.clone())
        });
    }

    /// Admits preview rows cut where they were read. It never reopens a window closed by a change,
    /// such as an undo made here before its event.
    pub(crate) fn admit_preview(&mut self, rows: &[Row]) {
        if !matches!(self.window, Window::Invalidated | Window::Rechecking(..)) {
            self.admit_window(rows);
        }
    }

    pub(in crate::chat) fn revoke_window(&mut self) {
        if !matches!(self.window, Window::Invalidated) {
            self.window = Window::Unverified;
        }
    }

    // The broker already filters by native sequence. Random prompt IDs do not
    // sort in that order. Still honor an exact boundary while a refresh settles.
    pub(crate) fn broker_rows<'a>(&self, rows: &'a [Row]) -> &'a [Row] {
        self.boundary()
            .and_then(|id| rows.iter().position(|row| row.id == id))
            .map_or(rows, |cut| &rows[..cut])
    }

    pub(crate) fn visible<'a>(&self, rows: &'a [Row]) -> &'a [Row] {
        if matches!(self.window, Window::Invalidated) {
            return &[];
        }
        // A passive refresh revokes mutation authority, not the last display.
        let Some(boundary) = &self.boundary else {
            return rows;
        };
        if matches!(self.window, Window::Rechecking(..)) {
            return &[];
        }
        // Admission covers only the installed window, never subsequent appends.
        if let Window::Admitted(len, last) = &self.window
            && let Some(window) = rows.get(..*len)
            && window.last().is_some_and(|row| row.id == *last)
        {
            return self.broker_rows(window);
        }
        // Only a resident boundary proves the order of an unverified page.
        &rows[..rows.iter().position(|row| row.id == *boundary).unwrap_or(0)]
    }

    pub(crate) fn pending(&self) -> bool {
        self.job.is_some()
            || self
                .confirmation
                .as_ref()
                .is_some_and(|(owner, ..)| owner.strong_count() > 0)
    }

    #[cfg(test)]
    pub(crate) fn test_mark_pending(&mut self) {
        let (cancel, _) = bounded(1);
        let (_, returned) = bounded(1);
        self.job = Some(Job {
            scope: Weak::new(),
            cancel,
            returned,
            error_title: "alertDialog.fallbackTitle.error",
            error: "rune.message_action_error",
            reread: false,
            pruning_turns: Vec::new(),
            pruning_parts: Vec::new(),
            return_focus: None,
            draft_at_start: super::empty_draft_snapshot(),
        });
    }

    pub(crate) fn confirmation_open(&self, scope: &Rc<()>) -> bool {
        self.confirmation
            .as_ref()
            .is_some_and(|(owner, ..)| owner.ptr_eq(&Rc::downgrade(scope)))
    }

    pub(crate) fn error_dialog_open(&self, scope: &Rc<()>) -> bool {
        self.errors
            .front()
            .is_some_and(|error| error.scope.ptr_eq(&Rc::downgrade(scope)))
    }

    #[cfg(test)]
    pub(super) fn modal_open(&self, scope: &Rc<()>) -> bool {
        self.confirmation_open(scope) || self.error_dialog_open(scope)
    }

    pub(crate) fn menu_open(&self) -> bool {
        self.open_menu.is_some()
    }

    #[cfg(test)]
    pub(crate) fn fixture_open_menu(&mut self, id: Option<&str>) {
        self.open_menu = id.map(|id| menu::Target::Message {
            id: id.to_owned(),
            segment: id.to_owned(),
        });
    }

    #[cfg(test)]
    pub(crate) fn fixture_confirmation(&mut self, scope: &Rc<()>, preview: Option<PrunePreview>) {
        self.confirmation = preview.map(|preview| {
            let confirmation = PruneConfirmation {
                anchor: preview.message_id().to_owned(),
                previews: vec![preview],
            };
            (Rc::downgrade(scope), confirmation, None)
        });
    }

    #[cfg(test)]
    pub(crate) fn fixture_turn_confirmation(&mut self, scope: &Rc<()>) {
        let confirmation = PruneConfirmation {
            anchor: "msg_1".into(),
            previews: Vec::new(),
        };
        self.confirmation = Some((Rc::downgrade(scope), confirmation, None));
    }

    #[cfg(test)]
    pub(crate) fn fixture_set_pending(&mut self) {
        let (cancel, _) = bounded(1);
        let (_, returned) = bounded(1);
        self.job = Some(Job {
            scope: Weak::new(),
            cancel,
            returned,
            error_title: "",
            error: "",
            reread: false,
            pruning_turns: Vec::new(),
            pruning_parts: Vec::new(),
            return_focus: None,
            draft_at_start: super::empty_draft_snapshot(),
        });
    }

    #[cfg(test)]
    pub(in crate::chat) fn fixture_set_boundary(&mut self, id: Option<&str>) {
        self.confirm_boundary(id.map(str::to_owned));
    }
}

pub(super) fn available(s: &State) -> bool {
    s.phase == Phase::Ready
        && settled(s)
        && s.reader.as_ref().is_none_or(|reader| !reader.blocks_send())
}

/// Forking copies completed messages, which OpenCode allows while the session runs (as Tauri
/// does); reverting interrupts a busy session before staging, while pruning waits for it to
/// finish since the native claim-fence refuses SQLite writes during an active turn.
pub(in crate::chat) fn can_fork(s: &State) -> bool {
    matches!(s.phase, Phase::Ready | Phase::Streaming)
        && settled(s)
        && shown_rows_actionable(s)
        && crate::launcher::can_change_session(s)
}

pub(in crate::chat) fn can_revert(s: &State) -> bool {
    matches!(s.phase, Phase::Ready | Phase::Streaming)
        && settled(s)
        && shown_rows_actionable(s)
        && !s.composer.device.busy()
}

fn shown_rows_actionable(s: &State) -> bool {
    s.reader
        .as_ref()
        .is_none_or(|reader| !reader.blocks_message_actions())
}

fn settled(s: &State) -> bool {
    has_authoritative_history(s)
        && !s.screen.is_launcher()
        && !s.composer.pending()
        && s.composer.unconfirmed_id().is_none()
        && !crate::git::placement_unconfirmed(s)
        && crate::chat::input_ready(s)
        && !s.transcript_display.messages.pending()
}

pub(crate) fn has_authoritative_history(s: &State) -> bool {
    crate::launcher::pending_selection(s).is_none()
        && s.reader.as_ref().is_none_or(|reader| {
            !reader.provisional() && !reader.reconnect_sync_pending() && !reader.unreadable()
        })
}

#[cfg(test)]
#[test]
fn seed_backend_replaces_stale_connection_or_worktree_without_refreshing() {
    let base = Backend {
        workspace: "ws-1".into(),
        session: "ses-1".into(),
        session_directory: Some("/repo/wt-a".into()),
        ..Backend::unauthenticated("http://127.0.0.1:4110").unwrap()
    };
    let mut actions = Actions::default();
    actions.seed_backend(base.clone());
    actions.boundary = Some("m-old".into());
    actions.boundary_confirmed = true;
    assert!(!actions.refresh_boundary);

    // Identical scope keeps existing state intact and does not arm refresh.
    actions.seed_backend(base.clone());
    assert_eq!(actions.boundary.as_deref(), Some("m-old"));
    assert!(!actions.refresh_boundary);

    // Same session on a new worktree directory replaces backend & clears stale state without refresh.
    let moved = Backend {
        session_directory: Some("/repo/wt-b".into()),
        ..base.clone()
    };
    actions.seed_backend(moved.clone());
    assert_eq!(
        actions
            .backend
            .as_ref()
            .and_then(|b| b.session_directory.as_deref()),
        Some("/repo/wt-b")
    );
    assert!(actions.boundary.is_none());
    assert!(!actions.refresh_boundary);

    // Re-authenticated client connection on the same session also replaces backend without refresh.
    actions.boundary = Some("m-stale".into());
    let reauthed = Backend {
        workspace: "ws-1".into(),
        session: "ses-1".into(),
        session_directory: Some("/repo/wt-b".into()),
        ..Backend::unauthenticated("http://127.0.0.1:4110").unwrap()
    };
    actions.seed_backend(reauthed.clone());
    assert!(
        actions
            .backend
            .as_ref()
            .is_some_and(|b| b.client.same_connection(&reauthed.client))
    );
    assert!(actions.boundary.is_none());
    assert!(!actions.refresh_boundary);
}

#[cfg(test)]
#[test]
fn a_preview_never_reopens_a_window_closed_by_a_change() {
    let row = serde_json::json!({"id": "m-1", "type": "user", "text": "undone"});
    let rows: Vec<Row> = vec![crate::history::decode_message(&row).unwrap().into()];

    let mut actions = Actions::default();
    actions.invalidate_boundary();
    actions.admit_preview(&rows);
    assert!(actions.visible(&rows).is_empty(), "invalidated");

    let mut actions = Actions::default();
    actions.admit_window(&rows);
    actions.confirm_boundary(Some("m-0".into()));
    actions.refresh();
    actions.admit_preview(&rows);
    assert!(actions.visible(&rows).is_empty(), "rechecking");
}
