use crate::{Phase, State, backend::Backend, history::Row, platform};
use codenomad_client::{
    Receiver, Sender,
    backend::HistoryFence,
    bounded,
    message_actions::{PrunePartTarget, PrunePreview, PruneUnavailable},
};
use rune::Tx;
use std::{
    collections::VecDeque,
    rc::{Rc, Weak},
};

mod menu;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
pub(in crate::chat) use codenomad_client::message_actions::{
    PrunePartIdentity as PartIdentity, PrunePartTarget as PartTarget,
};
pub(crate) use menu::error_overlay;
pub(super) use menu::{
    actions_with_id, overlays, queued_actions, queued_actions_open, resize_queue_focus, restore,
};

pub(super) enum PruneConfirmation {
    Single(PrunePreview),
    Turn {
        anchor: String,
        tools: usize,
        reasoning: usize,
        targets: Vec<PrunePartTarget>,
    },
}

#[derive(Clone)]
pub(super) enum ReturnFocus {
    Control(String),
    Message {
        action: &'static str,
        segment: String,
    },
}

enum ErrorMessage {
    Key(&'static str),
    Text(String),
}

struct ActionError {
    scope: Weak<()>,
    title: &'static str,
    message: ErrorMessage,
    return_focus: Option<ReturnFocus>,
}

enum Window {
    Unverified,
    Admitted(usize, String),
    Rechecking(usize, String),
    Invalidated,
}

impl Default for Window {
    fn default() -> Self {
        Self::Unverified
    }
}

#[derive(Default)]
pub(crate) struct Actions {
    backend: Option<Backend>,
    boundary: Option<String>,
    window: Window,
    boundary_confirmed: bool,
    refresh_boundary: bool,
    retried_boundary: bool,
    read: Option<(
        HistoryFence,
        Receiver<codenomad_client::history::Result<Option<String>>>,
    )>,
    job: Option<Job>,
    revert_read: Option<Sender<()>>,
    confirmation: Option<(Weak<()>, PruneConfirmation, Option<ReturnFocus>)>,
    errors: VecDeque<ActionError>,
    menu: rune_theme_codenomad::action_menu::State<State>,
    open_menu: Option<menu::Target>,
    pub(crate) speech: super::speech::Playback,
}

struct Job {
    scope: Weak<()>,
    cancel: Sender<()>,
    returned: Receiver<codenomad_client::history::Result<Outcome>>,
    error_title: &'static str,
    error: &'static str,
    reread: bool,
    pruning_turns: Vec<String>,
    pruning_parts: Vec<PrunePartTarget>,
    return_focus: Option<ReturnFocus>,
    /// The navigation ticket at dispatch: a fork opens only if nothing navigated since.
    navigation: u64,
    /// The composer draft when a revert was clicked: the reverted prompt replaces it, but not
    /// text typed while the revert was in flight.
    draft_at_start: DraftSnapshot,
}

enum Intent {
    Edit(Row),
    Restore,
    Fork(String),
    PreviewPrune(String),
    Prune(PrunePreview),
    PruneParts {
        anchor: Option<String>,
        targets: Vec<PrunePartTarget>,
    },
}

enum Outcome {
    Edit { id: String, text: String },
    Restore,
    Fork(String),
    PreviewPrune(PrunePreview),
    Pruned,
}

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

    pub(super) fn suspend(&mut self) {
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

    pub(super) fn bind(&mut self, backend: Backend) {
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

    pub(super) fn refresh(&mut self) {
        // A detached reader keeps its page across reconnect without another sync.
        if self.boundary_confirmed
            && let Window::Admitted(len, last) = &mut self.window
        {
            self.window = Window::Rechecking(*len, std::mem::take(last));
        }
        self.boundary_confirmed = false;
        self.refresh_boundary = true;
        self.retried_boundary = false;
    }

    pub(super) fn offline(&mut self) {
        self.cancel_actions();
        if !self.boundary_confirmed && matches!(self.window, Window::Admitted(..)) {
            self.window = Window::Unverified;
        }
        self.refresh();
        self.read = None;
        self.refresh_boundary = false;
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

    pub(super) fn has_restore(&self) -> bool {
        self.boundary.is_some()
    }

    fn confirm_boundary(&mut self, boundary: Option<String>) {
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

    pub(super) fn has_open_menu(&self, id: &str) -> bool {
        matches!(&self.open_menu, Some(menu::Target::Message { segment, .. }) if segment == id)
    }

    pub(super) fn set_error(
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
        message: String,
        return_focus: Option<String>,
    ) {
        self.push_error(ActionError {
            scope: Rc::downgrade(scope),
            title: "commands.removeSessionTechnicalParts.failed.title",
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

    pub(super) fn boundary(&self) -> Option<&str> {
        self.boundary.as_deref()
    }

    pub(super) fn admit_window(&mut self, rows: &[Row]) {
        self.window = rows.last().map_or(Window::Unverified, |last| {
            Window::Admitted(rows.len(), last.id.clone())
        });
    }

    pub(super) fn revoke_window(&mut self) {
        if !matches!(self.window, Window::Invalidated) {
            self.window = Window::Unverified;
        }
    }

    // The broker already filters by native sequence. Random prompt IDs do not
    // sort in that order. Still honor an exact boundary while a refresh settles.
    pub(super) fn broker_rows<'a>(&self, rows: &'a [Row]) -> &'a [Row] {
        self.boundary()
            .and_then(|id| rows.iter().position(|row| row.id == id))
            .map_or(rows, |cut| &rows[..cut])
    }

    pub(super) fn visible<'a>(&self, rows: &'a [Row]) -> &'a [Row] {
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
            navigation: 0,
            draft_at_start: Default::default(),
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
    fn modal_open(&self, scope: &Rc<()>) -> bool {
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
            (
                Rc::downgrade(scope),
                PruneConfirmation::Single(preview),
                None,
            )
        });
    }

    #[cfg(test)]
    pub(crate) fn fixture_turn_confirmation(&mut self, scope: &Rc<()>) {
        self.confirmation = Some((
            Rc::downgrade(scope),
            PruneConfirmation::Turn {
                anchor: "msg_1".into(),
                tools: 1,
                reasoning: 0,
                targets: Vec::new(),
            },
            None,
        ));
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
            navigation: 0,
            draft_at_start: Default::default(),
        });
    }

    #[cfg(test)]
    pub(in crate::chat) fn fixture_set_boundary(&mut self, id: Option<&str>) {
        self.confirm_boundary(id.map(str::to_owned));
    }
}

pub(in crate::chat) fn has_backend(s: &State) -> bool {
    s.transcript_display.messages.backend.is_some()
}

pub(in crate::chat) fn can_delete_parts(s: &State) -> bool {
    has_backend(s) && available(s)
}

pub(in crate::chat) fn show_delete_parts(s: &State) -> bool {
    has_backend(s) && s.phase == Phase::Ready
}

pub(in crate::chat) fn tool_target(message_id: &str, tool_id: &str) -> PartTarget {
    PartTarget {
        message_id: message_id.to_owned(),
        identity: PartIdentity::Tool {
            id: tool_id.to_owned(),
        },
    }
}

pub(in crate::chat) fn reasoning_target(
    message_id: &str,
    part: &crate::content::Reasoning,
) -> PartTarget {
    PartTarget {
        message_id: message_id.to_owned(),
        identity: PartIdentity::Reasoning {
            text: part.text.clone(),
            truncated_units: (part.retained_units < part.units).then_some(part.units),
            created: part.created,
            completed: part.completed,
        },
    }
}

fn local_identity_unique(s: &State, target: &PartTarget) -> bool {
    let Some(row) = s.messages.iter().find(|row| row.id == target.message_id) else {
        return false;
    };
    if !row.completed {
        return false;
    }
    let matches = row
        .parts
        .iter()
        .filter(|part| match (&target.identity, part) {
            (PartIdentity::Tool { id }, crate::content::Part::Tool(tool)) => tool.id == *id,
            (
                PartIdentity::Reasoning {
                    text,
                    truncated_units,
                    created,
                    completed,
                },
                crate::content::Part::Reasoning(reasoning),
            ) => {
                reasoning.text == *text
                    && (reasoning.retained_units < reasoning.units).then_some(reasoning.units)
                        == *truncated_units
                    && reasoning.created == *created
                    && reasoning.completed == *completed
            }
            _ => false,
        })
        .count();
    matches == 1
}

#[cfg(test)]
pub(in crate::chat) fn delete_parts(s: &mut State, targets: Vec<PrunePartTarget>) {
    delete_parts_with_focus(s, None, targets);
}

pub(in crate::chat) fn delete_parts_with_focus(
    s: &mut State,
    return_focus: Option<String>,
    targets: Vec<PrunePartTarget>,
) {
    delete_parts_with_anchor(s, None, return_focus.map(ReturnFocus::Control), targets);
}

fn delete_parts_with_anchor(
    s: &mut State,
    anchor: Option<String>,
    return_focus: Option<ReturnFocus>,
    targets: Vec<PrunePartTarget>,
) {
    if targets.is_empty() {
        return;
    }
    if targets
        .iter()
        .any(|target| !local_identity_unique(s, target))
    {
        let scope = s.input_scope.clone();
        let (title, message) = if anchor.is_some() {
            (
                "messageItem.actions.deleteTechnicalParts.failedTitle",
                "messageItem.actions.deleteTechnicalParts.failedMessage",
            )
        } else {
            (
                "messagePart.actions.deleteFailedTitle",
                "messagePart.actions.deleteFailedMessage",
            )
        };
        s.transcript_display
            .messages
            .set_error(&scope, title, message, return_focus);
        return;
    }
    start(s, Intent::PruneParts { anchor, targets }, return_focus);
}

fn available(s: &State) -> bool {
    s.phase == Phase::Ready && settled(s)
}

/// Forking copies completed messages, which OpenCode allows while the session runs (as Tauri
/// does); reverting interrupts a busy session before staging, while pruning waits for it to
/// finish since the native claim-fence refuses SQLite writes during an active turn.
pub(in crate::chat) fn can_fork(s: &State) -> bool {
    matches!(s.phase, Phase::Ready | Phase::Streaming)
        && settled(s)
        && crate::launcher::can_change_session(s)
}

pub(in crate::chat) fn can_revert(s: &State) -> bool {
    matches!(s.phase, Phase::Ready | Phase::Streaming) && settled(s) && !s.composer.device.busy()
}

fn settled(s: &State) -> bool {
    has_authoritative_history(s)
        && !s.screen.is_launcher()
        && !s.composer.pending()
        && s.composer.unconfirmed_id().is_none()
        && !crate::git::placement_unconfirmed(s)
        && crate::workspace::input_ready(s)
        && s.reader.as_ref().is_none_or(|reader| !reader.blocks_send())
        && !s.transcript_display.messages.pending()
}

pub(crate) fn has_authoritative_history(s: &State) -> bool {
    crate::launcher::pending_selection(s).is_none()
        && s.reader
            .as_ref()
            .is_none_or(|reader| !reader.provisional() && !reader.reconnect_sync_pending())
}

pub(crate) fn refresh_after_session_prune(s: &mut State) {
    s.transcript_display.messages.refresh();
    super::reader::refresh_after_message_action(s);
    s.revision += 1;
}

/// Entering Shell consumes `!` and can leave the text unchanged.
pub(super) type DraftSnapshot = (String, Vec<crate::composer::draft::Attachment>, bool);

pub(super) fn draft_snapshot(
    draft: &rune::TextEdit,
    composer: &crate::composer::Owner,
) -> DraftSnapshot {
    (
        draft.text.to_string(),
        composer.draft.attachments.clone(),
        composer.shell_mode,
    )
}

pub(crate) async fn read_revert(
    backend: &Backend,
    fence: &HistoryFence,
    cancelled: &Receiver<()>,
) -> codenomad_client::history::Result<Option<String>> {
    if !fence.is_current() {
        return Err("message action scope expired".into());
    }
    let boundary = platform::reads::cancellable(cancelled, backend.staged_revert())
        .await
        .ok_or("message read cancelled")??;
    if cancelled.is_closed() || !fence.is_current() {
        return Err("message action scope expired".into());
    }
    Ok(boundary)
}

async fn stage_prompt(
    backend: &Backend,
    row: &Row,
    fence: &HistoryFence,
    cancelled: &Receiver<()>,
    reads: &platform::reads::Reads,
) -> codenomad_client::history::Result<(String, String)> {
    let text = platform::reads::cancellable(cancelled, async {
        let _slot = if row.truncated_user_digest().is_some() {
            Some(
                reads
                    .visible(cancelled)
                    .await
                    .ok_or("message read cancelled")?,
            )
        } else {
            None
        };
        if !fence.is_current() {
            return Err("message action scope expired".into());
        }
        backend.user_message_text(row).await
    })
    .await
    .ok_or("message read cancelled")??;
    backend
        .stage_message_revert(&row.id, fence, cancelled)
        .await?;
    if cancelled.is_closed() || !fence.placement_current() {
        return Err("message action scope expired".into());
    }
    Ok((row.id.clone(), text))
}

pub(crate) fn undo_last(
    s: &mut State,
    backend: &Backend,
    (cancel, cancelled): (Sender<()>, Receiver<()>),
) -> impl Future<Output = codenomad_client::history::Result<Option<(String, String)>>> + use<> {
    let rows = s.messages.clone();
    let reads = s.reads.clone();
    let backend = backend.clone();
    let fence = backend.history_fence();
    let owner = &mut s.transcript_display.messages;
    let confirmed = owner.confirmed_revert().map(str::to_owned);
    owner.track_revert_read(cancel);
    async move {
        let boundary = read_revert(&backend, &fence, &cancelled).await?;
        if confirmed.is_some() && confirmed != boundary {
            return Err("revert boundary changed".into());
        }
        // A broker-filtered window can omit the confirmed boundary entirely.
        let end = match boundary {
            None => rows.len(),
            Some(id) => match rows.iter().position(|row| row.id == id) {
                Some(index) => index,
                None if confirmed.is_some() => rows.len(),
                None => return Err("unconfirmed revert boundary outside history".into()),
            },
        };
        let Some(row) = rows[..end]
            .iter()
            .rfind(|row| row.role == "user" && !row.id.is_empty())
        else {
            return Ok(None);
        };
        stage_prompt(&backend, row, &fence, &cancelled, &reads)
            .await
            .map(Some)
    }
}

fn start(s: &mut State, intent: Intent, return_focus: Option<ReturnFocus>) {
    let allowed = match &intent {
        Intent::Fork(_) => can_fork(s),
        Intent::Edit(_) => can_revert(s),
        _ => available(s),
    };
    if !allowed {
        return;
    }
    if s.transcript_display.messages.backend.is_none() {
        return;
    }
    // Forking navigates: a notification clicked or a history search opened before it must not
    // open afterwards, while a click after it still wins (the job keeps the ticket it was given).
    let navigation = if matches!(&intent, Intent::Fork(_)) {
        crate::timeline::search::cancel_destination(s);
        s.notifications.supersede_navigation()
    } else {
        s.notifications.navigation_ticket()
    };
    let owner = &mut s.transcript_display.messages;
    let Some(backend) = owner.backend.clone() else {
        return;
    };
    let (error_title, error, reread, pruning_turns, pruning_parts) = match &intent {
        Intent::Edit(_) => (
            "sessionView.alerts.revertFailed.title",
            "sessionView.alerts.revertFailed.message",
            true,
            Vec::new(),
            Vec::new(),
        ),
        Intent::Restore if owner.can_restore() => (
            "commands.redoLastMessage.failed.title",
            "commands.redoLastMessage.failed.message",
            true,
            Vec::new(),
            Vec::new(),
        ),
        Intent::Fork(_) => (
            "sessionView.alerts.forkFailed.title",
            "sessionView.alerts.forkFailed.message",
            false,
            Vec::new(),
            Vec::new(),
        ),
        Intent::PreviewPrune(id) => (
            "messageItem.actions.deleteTechnicalParts.failedTitle",
            "messageItem.actions.deleteTechnicalParts.failedMessage",
            false,
            vec![id.clone()],
            Vec::new(),
        ),
        Intent::Prune(preview) => (
            "messageItem.actions.deleteTechnicalParts.failedTitle",
            "messageItem.actions.deleteTechnicalParts.failedMessage",
            true,
            vec![preview.message_id().to_owned()],
            Vec::new(),
        ),
        Intent::PruneParts { anchor, targets } => {
            if let Some(anchor_id) = anchor {
                (
                    "messageItem.actions.deleteTechnicalParts.failedTitle",
                    "messageItem.actions.deleteTechnicalParts.failedMessage",
                    true,
                    vec![anchor_id.clone()],
                    Vec::new(),
                )
            } else {
                (
                    "messagePart.actions.deleteFailedTitle",
                    "messagePart.actions.deleteFailedMessage",
                    true,
                    Vec::new(),
                    targets.clone(),
                )
            }
        }
        _ => return,
    };
    let (cancel, cancelled) = bounded(1);
    let (done, returned) = bounded(1);
    let draft_at_start = draft_snapshot(&s.draft, &s.composer);
    let reads = s.reads.clone();
    let owner = &mut s.transcript_display.messages;
    let fence = backend.history_fence();
    if matches!(intent, Intent::Edit(_) | Intent::Restore) {
        owner.track_revert_read(cancel.clone());
    }
    owner.job = Some(Job {
        scope: Rc::downgrade(&s.input_scope),
        cancel,
        returned,
        error_title,
        error,
        reread,
        pruning_turns,
        pruning_parts,
        return_focus,
        navigation,
        draft_at_start,
    });
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = async {
            if cancelled.is_closed() {
                return Err("message action scope expired".into());
            }
            Ok(match intent {
                Intent::Edit(row) => {
                    let (id, text) =
                        stage_prompt(&backend, &row, &fence, &cancelled, &reads).await?;
                    Outcome::Edit { id, text }
                }
                Intent::Restore => {
                    if !fence.is_current() {
                        return Err("message action scope expired".into());
                    }
                    backend.clear_message_revert().await?;
                    Outcome::Restore
                }
                Intent::Fork(id) => {
                    Outcome::Fork(backend.fork_after_message(&id, &cancelled).await?)
                }
                Intent::PreviewPrune(id) => {
                    Outcome::PreviewPrune(backend.preview_message_prune(&id).await?)
                }
                Intent::Prune(preview) => {
                    backend.prune_message(preview).await?;
                    Outcome::Pruned
                }
                Intent::PruneParts { targets, .. } => {
                    backend.prune_selected_parts(&targets, &cancelled).await?;
                    Outcome::Pruned
                }
            })
        }
        .await;
        let _ = done.send(result).await;
        wake();
    });
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = menu::poll(s, tx) | super::speech::poll(s);
    let owner = &mut s.transcript_display.messages;
    if owner
        .confirmation
        .as_ref()
        .is_some_and(|(scope, ..)| !scope.ptr_eq(&Rc::downgrade(&s.input_scope)))
    {
        owner.confirmation = None;
        changed = true;
    }
    if let Some(job) = &owner.job {
        if let Ok(result) = job.returned.try_recv() {
            let current =
                job.scope.ptr_eq(&Rc::downgrade(&s.input_scope)) && !s.screen.is_launcher();
            let error_title = job.error_title;
            let error = job.error;
            let reread = job.reread;
            let return_focus = job.return_focus.clone();
            let navigation = job.navigation;
            let draft_unchanged = job.draft_at_start == draft_snapshot(&s.draft, &s.composer);
            owner.job = None;
            if reread {
                if matches!(&result, Ok(Outcome::Edit { .. } | Outcome::Restore)) {
                    owner.invalidate_boundary();
                } else {
                    owner.refresh();
                }
                if current {
                    super::reader::refresh_after_message_action(s);
                }
            }
            if current {
                match result {
                    Ok(Outcome::Edit { id, text }) => {
                        s.transcript_display.messages.boundary = Some(id);
                        s.revision += 1;
                        if draft_unchanged && !s.composer.device.busy() {
                            s.composer.exit_shell_mode();
                            s.composer.draft = Default::default();
                            s.composer.attachments_missing = false;
                            s.composer.recall = None;
                            s.composer.builtin_slash.notice = None;
                            s.draft.replace_text(&text);
                            s.composer.draft_was_empty.set(s.draft.text.is_empty());
                            crate::composer::record_undo_prefill(s);
                            s.composer.picker.changed(&s.draft, &s.reads, &s.wake);
                            tx.focus("composer", false);
                            crate::workspace::capture(s);
                        }
                    }
                    Ok(Outcome::Restore) => {
                        s.transcript_display.messages.boundary = None;
                        s.revision += 1;
                        crate::composer::clear_undo_prefill(s);
                    }
                    // A newer navigation wins; the fork stays in the session list.
                    Ok(Outcome::Fork(id)) => crate::launcher::choose_after(s, id, navigation, tx),
                    Ok(Outcome::PreviewPrune(preview)) => {
                        s.transcript_display.messages.confirmation = Some((
                            Rc::downgrade(&s.input_scope),
                            PruneConfirmation::Single(preview),
                            return_focus,
                        ));
                    }
                    Err(err) => {
                        let scope = s.input_scope.clone();
                        let message = if err.is::<PruneUnavailable>() {
                            "session.messageActions.serverUnavailable"
                        } else {
                            error
                        };
                        s.transcript_display.messages.set_error(
                            &scope,
                            error_title,
                            message,
                            return_focus,
                        );
                    }
                    _ => (),
                }
            }
            changed = true;
        } else if job.returned.is_closed() {
            owner.job = None;
            changed = true;
        }
    }
    let owner = &mut s.transcript_display.messages;
    if let Some((fence, read)) = &owner.read {
        if let Ok(result) = read.try_recv() {
            let current = fence.is_current();
            owner.read = None;
            if !current && !owner.refresh_boundary && !owner.retried_boundary {
                owner.refresh_boundary = true;
                owner.retried_boundary = true;
            }
            if current
                && let Ok(boundary) = result
                && !owner.refresh_boundary
            {
                let changed_boundary = owner.boundary != boundary;
                owner.confirm_boundary(boundary);
                // Detached pages do not receive a tail sync. RevertChanged can
                // already have started a replacement, or it may have arrived first.
                if s.history_detached
                    && matches!(owner.window, Window::Unverified)
                    && (changed_boundary || owner.boundary.is_some())
                    && s.reader
                        .as_ref()
                        .is_some_and(super::reader::Reader::has_visible_window)
                {
                    super::reader::refresh_window(s);
                }
                s.revision += 1;
            }
            changed = true;
        } else if read.is_closed() {
            owner.read = None;
        }
    }
    let owner = &mut s.transcript_display.messages;
    if !s.screen.is_launcher()
        && owner.job.is_none()
        && owner.read.is_none()
        && owner.refresh_boundary
        && let Some(backend) = owner.backend.clone()
    {
        let fence = backend.history_fence();
        if !fence.is_current() {
            return changed;
        }
        owner.refresh_boundary = false;
        let (done, read) = bounded(1);
        owner.read = Some((fence, read));
        // A failed palette redo invalidates the page without requesting a
        // replacement. Let the broker recover it independently of this GET.
        if matches!(owner.window, Window::Invalidated)
            && s.reader
                .as_ref()
                .is_some_and(super::reader::Reader::has_visible_window)
        {
            super::reader::refresh_window(s);
        }
        let wake = s.wake.clone();
        platform::spawn(async move {
            let _ = done.send(backend.staged_revert().await).await;
            wake();
        });
    }
    changed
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
