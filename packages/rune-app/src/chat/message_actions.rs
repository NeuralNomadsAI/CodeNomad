use crate::{Phase, State, backend::Backend, platform};
use codenomad_client::{
    Receiver, Sender, bounded,
    message_actions::{PrunePartTarget, PrunePreview, PruneUnavailable},
};
use rune::Tx;
use std::rc::{Rc, Weak};

mod menu;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
pub(in crate::chat) use codenomad_client::message_actions::{
    PrunePartIdentity as PartIdentity, PrunePartTarget as PartTarget,
};
pub(super) use menu::{
    actions, actions_with_id, overlays, queued_actions, queued_actions_open, resize_queue_focus,
    restore,
};

pub(super) enum PruneConfirmation {
    Single(PrunePreview),
    Turn {
        tools: usize,
        reasoning: usize,
        targets: Vec<PrunePartTarget>,
    },
}

#[derive(Default)]
pub(crate) struct Actions {
    backend: Option<Backend>,
    boundary: Option<String>,
    boundary_confirmed: bool,
    refresh_boundary: bool,
    retried_boundary: bool,
    read: Option<(
        codenomad_client::backend::HistoryFence,
        Receiver<codenomad_client::history::Result<Option<String>>>,
    )>,
    job: Option<Job>,
    confirmation: Option<(Weak<()>, PruneConfirmation)>,
    pub(super) error: Option<&'static str>,
    menu: rune_theme_codenomad::action_menu::State<State>,
    open_menu: Option<menu::Target>,
    pub(crate) speech: super::speech::Playback,
}

struct Job {
    scope: Weak<()>,
    cancel: Sender<()>,
    returned: Receiver<codenomad_client::history::Result<Outcome>>,
    error: &'static str,
    reread: bool,
}

enum Intent {
    Edit { id: String, text: String },
    Restore,
    Fork(String),
    PreviewPrune(String),
    Prune(PrunePreview),
    PruneParts(Vec<PrunePartTarget>),
}

enum Outcome {
    Edit { id: String, text: String },
    Restore,
    Fork(String),
    PreviewPrune(PrunePreview),
    Pruned,
}

impl Actions {
    pub(super) fn suspend(&mut self) {
        menu::close(self);
        self.speech.stop();
        if let Some(job) = &mut self.job {
            job.cancel.close();
            job.scope = Weak::new();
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
        self.invalidate_boundary();
    }

    pub(super) fn offline(&mut self) {
        self.suspend();
        self.read = None;
        self.refresh_boundary = false;
        self.boundary_confirmed = false;
    }

    pub(crate) fn invalidate_boundary(&mut self) {
        self.boundary_confirmed = false;
        self.refresh_boundary = true;
        self.retried_boundary = false;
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

    pub(crate) fn confirm_revert(&mut self, boundary: Option<String>) {
        if self.backend.is_some() {
            // A native event or another writer can overtake the HTTP receipt.
            self.invalidate_boundary();
        } else {
            self.boundary = boundary;
            self.boundary_confirmed = true;
        }
    }

    pub(crate) fn backend(&self) -> Option<&Backend> {
        self.backend.as_ref()
    }

    pub(super) fn has_open_menu(&self, id: &str) -> bool {
        matches!(&self.open_menu, Some(menu::Target::Message(open)) if open == id)
    }

    pub(super) fn has_error(&self) -> bool {
        self.error.is_some()
    }

    pub(super) fn visible<'a>(&self, rows: &'a [crate::history::Row]) -> &'a [crate::history::Row] {
        if let Some(boundary) = &self.boundary
            && let Some(first_hidden) = rows.iter().position(|row| row.id >= *boundary)
        {
            &rows[..first_hidden]
        } else {
            rows
        }
    }

    pub(crate) fn pending(&self) -> bool {
        self.job.is_some() || self.confirmation.is_some()
    }

    #[cfg(test)]
    pub(crate) fn test_mark_pending(&mut self) {
        let (cancel, _) = bounded(1);
        let (_, returned) = bounded(1);
        self.job = Some(Job {
            scope: Weak::new(),
            cancel,
            returned,
            error: "rune.message_action_error",
            reread: false,
        });
    }

    pub(crate) fn confirmation_open(&self, scope: &Rc<()>) -> bool {
        self.confirmation
            .as_ref()
            .is_some_and(|(owner, _)| owner.ptr_eq(&Rc::downgrade(scope)))
    }

    pub(crate) fn menu_open(&self) -> bool {
        self.open_menu.is_some()
    }

    #[cfg(test)]
    pub(crate) fn fixture_open_menu(&mut self, id: Option<&str>) {
        self.open_menu = id.map(|id| menu::Target::Message(id.to_owned()));
    }

    #[cfg(test)]
    pub(crate) fn fixture_confirmation(&mut self, scope: &Rc<()>, preview: Option<PrunePreview>) {
        self.confirmation =
            preview.map(|preview| (Rc::downgrade(scope), PruneConfirmation::Single(preview)));
    }

    #[cfg(test)]
    pub(crate) fn fixture_set_pending(&mut self) {
        let (cancel, _) = bounded(1);
        let (_, returned) = bounded(1);
        self.job = Some(Job {
            scope: Weak::new(),
            cancel,
            returned,
            error: "",
            reread: false,
        });
    }

    #[cfg(test)]
    pub(in crate::chat) fn fixture_set_boundary(&mut self, id: Option<&str>) {
        self.boundary = id.map(str::to_owned);
        self.boundary_confirmed = true;
    }
}

pub(in crate::chat) fn has_backend(s: &State) -> bool {
    s.transcript_display.messages.backend.is_some()
}

pub(in crate::chat) fn can_delete_parts(s: &State) -> bool {
    has_backend(s) && available(s)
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

pub(in crate::chat) fn delete_parts(s: &mut State, targets: Vec<PrunePartTarget>) {
    if targets.is_empty() {
        return;
    }
    if targets
        .iter()
        .any(|target| !local_identity_unique(s, target))
    {
        s.transcript_display.messages.error = Some("messagePart.actions.deleteFailedMessage");
        return;
    }
    start(s, Intent::PruneParts(targets));
}

fn available(s: &State) -> bool {
    s.phase == Phase::Ready
        && has_authoritative_history(s)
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
        && !s
            .reader
            .as_ref()
            .is_some_and(crate::chat::reader::Reader::provisional)
}

fn empty_draft(s: &State) -> bool {
    s.draft.text.is_empty()
        && s.composer.draft.active_count(&s.draft) == 0
        && !s.composer.attachments_missing
        && !s.composer.device.busy()
}

fn start(s: &mut State, intent: Intent) {
    if !available(s)
        || matches!(&intent, Intent::Edit { .. }) && !empty_draft(s)
        || matches!(&intent, Intent::Fork(_)) && !crate::launcher::can_change_session(s)
    {
        return;
    }
    let owner = &mut s.transcript_display.messages;
    let Some(backend) = owner.backend.clone() else {
        return;
    };
    let (error, reread) = match &intent {
        Intent::Edit { .. } => ("sessionView.alerts.revertFailed.message", true),
        Intent::Restore if owner.can_restore() => ("commands.redoLastMessage.failed.message", true),
        Intent::Fork(_) => ("sessionView.alerts.forkFailed.message", false),
        Intent::PreviewPrune(_) => (
            "messageItem.actions.deleteTechnicalParts.failedMessage",
            false,
        ),
        Intent::Prune(_) => (
            "messageItem.actions.deleteTechnicalParts.failedMessage",
            true,
        ),
        Intent::PruneParts(_) => ("messagePart.actions.deleteFailedMessage", true),
        _ => return,
    };
    let (cancel, cancelled) = bounded(1);
    let (done, returned) = bounded(1);
    owner.error = None;
    owner.job = Some(Job {
        scope: Rc::downgrade(&s.input_scope),
        cancel,
        returned,
        error,
        reread,
    });
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = async {
            if cancelled.is_closed() {
                return Err("message action scope expired".into());
            }
            Ok(match intent {
                Intent::Edit { id, text } => {
                    backend.stage_message_revert(&id).await?;
                    Outcome::Edit { id, text }
                }
                Intent::Restore => {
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
                Intent::PruneParts(targets) => {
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
    if let Some(job) = &owner.job {
        if let Ok(result) = job.returned.try_recv() {
            let current =
                job.scope.ptr_eq(&Rc::downgrade(&s.input_scope)) && !s.screen.is_launcher();
            let error = job.error;
            let reread = job.reread;
            owner.job = None;
            if reread {
                owner.invalidate_boundary();
                // Keep the last displayed page until its authoritative replacement arrives.
                if current {
                    super::reader::refresh_after_message_action(s);
                }
            }
            if current {
                match result {
                    Ok(Outcome::Edit { id, text }) => {
                        s.transcript_display.messages.boundary = Some(id);
                        s.revision += 1;
                        if empty_draft(s) {
                            s.composer.exit_shell_mode();
                            s.draft.replace_text(&text);
                            s.composer.picker.changed(&s.draft, &s.reads, &s.wake);
                            tx.focus("composer", false);
                            crate::workspace::capture(s);
                        }
                    }
                    Ok(Outcome::Restore) => {
                        s.transcript_display.messages.boundary = None;
                        s.revision += 1;
                    }
                    Ok(Outcome::Fork(id)) => crate::launcher::choose(s, id, tx),
                    Ok(Outcome::PreviewPrune(preview)) => {
                        s.transcript_display.messages.confirmation = Some((
                            Rc::downgrade(&s.input_scope),
                            PruneConfirmation::Single(preview),
                        ));
                    }
                    Err(err) => {
                        s.transcript_display.messages.error =
                            Some(if err.is::<PruneUnavailable>() {
                                "session.messageActions.serverUnavailable"
                            } else {
                                error
                            });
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
                owner.boundary = boundary;
                owner.boundary_confirmed = true;
                s.revision += 1;
            }
            changed = true;
        } else if read.is_closed() {
            owner.read = None;
        }
    }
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
        let wake = s.wake.clone();
        platform::spawn(async move {
            let _ = done.send(backend.staged_revert().await).await;
            wake();
        });
    }
    changed
}
