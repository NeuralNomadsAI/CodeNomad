//! Queued follow-up prompt state, header controls and scoped inbox mutations.
use super::{document, message_actions, transcript::format_message_timestamp};
use crate::{
    Phase, State,
    backend::Backend,
    content::Part,
    platform, screen,
    strings::{locale, t},
    transport::Command,
};
use codenomad_client::{
    Receiver, Sender, bounded,
    inbox::{FenceState, InboxDelta, InboxFence, InboxUnavailable, QueuedPrompt},
    prompt::Delivery,
};
use rune::{El, Tx, col};
use rune_theme_codenomad::{
    Space, attachment, form_controls,
    layout::{self, Layout},
    markdown::{self, ProseAccent},
    transcript,
};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

const COPY_FEEDBACK_SECONDS: f64 = 2.0;

#[derive(Default)]
pub(crate) struct Queue {
    backend: Option<Backend>,
    items: Vec<QueuedPrompt>,
    stale: bool,
    busy: Option<Job>,
    saved_edit: Option<String>,
    copied: Option<(String, f64)>,
    error: Option<&'static str>,
    error_item: Option<String>,
    announce_error: Option<&'static str>,
    mutation_epoch: u64,
    pending_sync: Option<u64>,
    deferred_snapshot: Option<(Vec<QueuedPrompt>, InboxFence)>,
}

struct Job {
    owner: Backend,
    cancel: Sender<()>,
    returned: Receiver<codenomad_client::history::Result<Outcome>>,
    suspended: bool,
    draft_at_start: super::message_actions::DraftSnapshot,
}

enum Intent {
    UpdateDelivery { id: String, delivery: Delivery },
    Edit { id: String, text: String },
    Remove { id: String },
}

enum Outcome {
    UpdatedDelivery { id: String, delivery: Delivery },
    Edited { id: String, text: String },
    Removed { id: String },
}

fn same_conversation(a: &Backend, b: &Backend) -> bool {
    a.workspace == b.workspace
        && a.session == b.session
        && a.client.same_connection(&b.client)
        && a.session_directory == b.session_directory
}

impl Queue {
    pub(super) fn bind(&mut self, backend: Backend) {
        if !self
            .backend
            .as_ref()
            .is_some_and(|old| same_conversation(old, &backend))
        {
            if let Some(job) = self.busy.take() {
                job.cancel.close();
            }
            *self = Self {
                backend: Some(backend),
                ..Self::default()
            };
        } else {
            self.backend = Some(backend);
            self.stale = true;
            self.mutation_epoch = 0;
            self.pending_sync = None;
            self.deferred_snapshot = None;
        }
    }

    pub(super) fn suspend(&mut self) {
        self.stale = true;
        self.deferred_snapshot = None;
        if let Some(job) = self.busy.as_mut() {
            job.suspended = true;
        }
    }

    pub(super) fn offline(&mut self) {
        self.stale = true;
        self.deferred_snapshot = None;
        if let Some(job) = self.busy.as_mut() {
            job.suspended = true;
        }
    }

    pub(super) fn clear(&mut self) {
        if let Some(job) = self.busy.take() {
            job.cancel.close();
        }
        self.items.clear();
        self.stale = false;
        self.saved_edit = None;
        self.copied = None;
        self.error = None;
        self.error_item = None;
        self.announce_error = None;
        self.mutation_epoch = 0;
        self.pending_sync = None;
        self.deferred_snapshot = None;
    }

    pub(super) fn set_items(&mut self, items: Vec<QueuedPrompt>) -> bool {
        let was_stale = std::mem::replace(&mut self.stale, false);
        let cleared_read_error = self.error == Some("promptQueue.error.message");
        if cleared_read_error {
            self.error = None;
            self.error_item = None;
        }
        if self.items == items && !was_stale && !cleared_read_error {
            return false;
        }
        self.items = items;
        true
    }

    pub(super) fn preview_delta(&self, delta: &InboxDelta) -> Option<Vec<QueuedPrompt>> {
        let mut next = self.items.clone();
        match delta {
            InboxDelta::Upsert(item) => {
                if let Some(existing) = next.iter_mut().find(|row| row.id == item.id) {
                    if existing == item {
                        return None;
                    }
                    *existing = item.clone();
                } else if next.len() < codenomad_client::inbox::MAX_ITEMS {
                    next.push(item.clone());
                } else {
                    return None;
                }
            }
            InboxDelta::Delivery { id, delivery } => {
                let existing = next.iter_mut().find(|row| row.id == *id)?;
                if existing.delivery == *delivery {
                    return None;
                }
                existing.delivery = *delivery;
            }
            InboxDelta::Removed(id) => {
                let before = next.len();
                next.retain(|row| row.id != *id);
                if next.len() == before {
                    return None;
                }
            }
        }
        Some(next)
    }

    pub(super) fn apply_preview(&mut self, items: Vec<QueuedPrompt>) {
        self.items = items;
    }

    pub(super) fn failed(&mut self) {
        self.stale = true;
        self.deferred_snapshot = None;
        self.error = Some("promptQueue.error.message");
        self.error_item = None;
        self.announce_error = Some("promptQueue.error.message");
    }

    fn advance_mutation_epoch(&mut self) -> u64 {
        self.mutation_epoch = self.mutation_epoch.saturating_add(1);
        self.pending_sync = Some(self.mutation_epoch);
        if self
            .deferred_snapshot
            .as_ref()
            .is_some_and(|(_, fence)| fence.sync_epoch() < self.mutation_epoch)
        {
            self.deferred_snapshot = None;
        }
        self.mutation_epoch
    }

    pub(crate) fn items(&self) -> &[QueuedPrompt] {
        &self.items
    }

    #[cfg(test)]
    pub(super) fn has_error(&self) -> bool {
        self.error.is_some()
    }

    pub(super) fn has_saved_edit(&self) -> bool {
        self.saved_edit.is_some()
    }

    pub(crate) fn pending(&self) -> bool {
        self.busy.is_some()
    }

    #[cfg(test)]
    pub(crate) fn is_stale(&self) -> bool {
        self.stale
    }

    #[cfg(test)]
    pub(crate) fn saved_edit(&self) -> Option<&str> {
        self.saved_edit.as_deref()
    }

    #[cfg(test)]
    pub(crate) fn fixture_set(&mut self, backend: Option<Backend>, items: Vec<QueuedPrompt>) {
        self.backend = backend;
        self.items = items;
        self.stale = false;
        self.saved_edit = None;
        self.copied = None;
        self.error = None;
        self.error_item = None;
        self.announce_error = None;
        self.mutation_epoch = 0;
        self.pending_sync = None;
        self.deferred_snapshot = None;
    }

    #[cfg(test)]
    pub(super) fn fixture_settle_remove(&mut self, id: String) {
        let backend = self.backend.clone().unwrap_or_else(|| {
            platform::block_on(Backend::connect("http://127.0.0.1:1/", "")).unwrap()
        });
        self.backend = Some(backend.clone());
        let (cancel, _) = bounded(1);
        let (tx, returned) = bounded(1);
        let _ = tx.try_send(Ok(Outcome::Removed { id }));
        self.busy = Some(Job {
            owner: backend,
            cancel,
            returned,
            suspended: false,
            draft_at_start: Default::default(),
        });
    }
}

pub(super) fn available(s: &State) -> bool {
    matches!(s.phase, Phase::Ready | Phase::Streaming)
        && !s.screen.is_launcher()
        && !s.history_detached
        && !crate::git::placement_unconfirmed(s)
        && crate::workspace::input_ready(s)
        && s.reader.as_ref().is_none_or(|reader| !reader.blocks_send())
        && !s.transcript_display.queue.stale
        && !s.transcript_display.queue.pending()
        && s.transcript_display.queue.backend.is_some()
}

pub(super) fn can_edit(s: &State) -> bool {
    !s.composer.device.busy() && !s.transcript_display.queue.has_saved_edit()
}

pub(super) fn pending_row<'a>(s: &'a State, id: &str) -> Option<&'a QueuedPrompt> {
    if s.history_detached
        || s.transcript_display
            .messages
            .visible(&s.messages)
            .iter()
            .any(|row| row.id == id)
    {
        return None;
    }
    s.transcript_display
        .queue
        .items()
        .iter()
        .find(|item| item.id == id)
}

pub(super) fn can_copy(item: &QueuedPrompt) -> bool {
    !item.text.trim().is_empty()
}

pub(super) fn is_copied(s: &State, id: &str) -> bool {
    s.transcript_display
        .queue
        .copied
        .as_ref()
        .is_some_and(|(copied_id, _)| copied_id == id)
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Copy,
    Delivery(Delivery),
    Edit,
    Remove,
}

pub(super) fn invoke(s: &mut State, id: &str, action: Action, tx: &mut Tx) {
    let Some(item) = pending_row(s, id) else {
        return;
    };
    let intent = match action {
        Action::Copy => {
            if can_copy(item) {
                let source = item.text.clone();
                s.transcript_display.children.cancel_copy();
                tx.copy(source);
                let until = tx.clock() + COPY_FEEDBACK_SECONDS;
                s.transcript_display.queue.copied = Some((id.to_owned(), until));
                tx.wake_at(until);
                s.revision += 1;
            }
            return;
        }
        Action::Delivery(delivery) if delivery != item.delivery => Intent::UpdateDelivery {
            id: id.to_owned(),
            delivery,
        },
        Action::Delivery(_) => return,
        Action::Edit => Intent::Edit {
            id: id.to_owned(),
            text: item.text.clone(),
        },
        Action::Remove => Intent::Remove { id: id.to_owned() },
    };
    start(s, intent);
}

fn start(s: &mut State, intent: Intent) {
    if !available(s) {
        return;
    }
    if let Intent::Edit { id, .. } = &intent
        && (!can_edit(s)
            || !s
                .transcript_display
                .queue
                .items
                .iter()
                .any(|item| &item.id == id && item.editable))
    {
        return;
    }
    let draft_at_start = super::message_actions::draft_snapshot(&s.draft, &s.composer);
    let owner = &mut s.transcript_display.queue;
    let Some(backend) = owner.backend.clone() else {
        return;
    };
    let (cancel, cancelled) = bounded(1);
    let (done, returned) = bounded(1);
    owner.error = None;
    owner.error_item = Some(match &intent {
        Intent::UpdateDelivery { id, .. } | Intent::Edit { id, .. } | Intent::Remove { id } => {
            id.clone()
        }
    });
    owner.announce_error = None;
    owner.busy = Some(Job {
        owner: backend.clone(),
        cancel,
        returned,
        suspended: false,
        draft_at_start,
    });
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = async {
            if cancelled.is_closed() {
                return Err("queued prompt scope expired".into());
            }
            Ok(match intent {
                Intent::UpdateDelivery { id, delivery } => {
                    backend.update_queued_prompt_delivery(&id, delivery).await?;
                    Outcome::UpdatedDelivery { id, delivery }
                }
                Intent::Edit { id, text } => {
                    backend.cancel_queued_prompt(&id).await?;
                    Outcome::Edited { id, text }
                }
                Intent::Remove { id } => {
                    backend.cancel_queued_prompt(&id).await?;
                    Outcome::Removed { id }
                }
            })
        }
        .await;
        let _ = done.send(result).await;
        wake();
    });
}

fn restore_draft(s: &mut State, text: &str, tx: &mut Tx) {
    s.composer.exit_shell_mode();
    s.composer.draft = Default::default();
    s.composer.attachments_missing = false;
    s.composer.recall = None;
    s.composer.builtin_slash.notice = None;
    s.composer.clear_undo_prefill_marker();
    s.draft.replace_text(text);
    s.composer.draft_was_empty.set(s.draft.text.is_empty());
    s.composer.picker.changed(&s.draft, &s.reads, &s.wake);
    tx.focus("composer", false);
    crate::workspace::capture(s);
}

fn request_sync(s: &mut State, epoch: u64, tx: &mut Tx) {
    let Some(commands) = &s.commands else {
        s.transcript_display.queue.pending_sync = None;
        return;
    };
    match commands.try_send(Command::SyncInbox(epoch)) {
        Ok(()) => s.transcript_display.queue.pending_sync = None,
        Err(err) if err.is_full() => {
            s.transcript_display.queue.pending_sync = Some(
                s.transcript_display
                    .queue
                    .pending_sync
                    .map_or(epoch, |prior| prior.max(epoch)),
            );
            tx.wake_after(std::time::Duration::from_millis(16));
        }
        Err(_) => {
            s.transcript_display.queue.pending_sync = None;
        }
    }
}

pub(super) fn receive_authoritative(
    s: &mut State,
    mut items: Vec<QueuedPrompt>,
    fence: Option<InboxFence>,
) -> bool {
    if let Some(fence) = fence {
        if fence.sync_epoch() < s.transcript_display.queue.mutation_epoch {
            return false;
        }
        match fence.check() {
            FenceState::Invalid => return false,
            FenceState::Deferred => {
                s.transcript_display.queue.deferred_snapshot = Some((items, fence));
                return false;
            }
            FenceState::Valid => {}
        }
    } else if s.transcript_display.queue.mutation_epoch > 0 {
        return false;
    }
    s.transcript_display.queue.deferred_snapshot = None;
    let replaced: Vec<String> = items
        .iter()
        .filter(|item| s.composer.is_optimistic(&item.id))
        .map(|item| item.id.clone())
        .collect();
    for opt in replaced {
        s.composer.clear_optimistic(Some(&opt));
        if let Some(index) = s.messages.iter().position(|row| row.id == opt) {
            s.messages.remove(index);
        }
    }
    items.retain(|item| {
        !s.messages
            .iter()
            .any(|row| row.id == item.id && !s.composer.is_optimistic(&row.id))
    });
    super::reader::preserve_anchor_on_inbox_change(s, &items);
    super::reader::reconcile_queued_bookmark(s, &items);
    let replay_replacement = s
        .transcript_display
        .reading()
        .queue_replay_replacement(s.transcript_display.queue.items(), &items);
    let changed = s.transcript_display.queue.set_items(items);
    if changed {
        s.transcript_display
            .reading_mut()
            .note_queue_layout_change(replay_replacement);
    }
    crate::composer::reconcile(s);
    changed
}

pub(crate) fn prune_committed(s: &mut State) -> bool {
    let has_committed = s.transcript_display.queue.items().iter().any(|item| {
        s.messages
            .iter()
            .any(|row| row.id == item.id && !s.composer.is_optimistic(&row.id))
    });
    if !has_committed {
        return false;
    }
    let next: Vec<QueuedPrompt> = s
        .transcript_display
        .queue
        .items()
        .iter()
        .filter(|item| {
            !s.messages
                .iter()
                .any(|row| row.id == item.id && !s.composer.is_optimistic(&row.id))
        })
        .cloned()
        .collect();
    super::reader::preserve_anchor_on_inbox_change(s, &next);
    let replay_replacement = s
        .transcript_display
        .reading()
        .queue_replay_replacement(s.transcript_display.queue.items(), &next);
    s.transcript_display.queue.apply_preview(next);
    s.transcript_display
        .reading_mut()
        .note_queue_layout_change(replay_replacement);
    true
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(epoch) = s.transcript_display.queue.pending_sync {
        request_sync(s, epoch, tx);
    }
    if let Some((items, fence)) = s.transcript_display.queue.deferred_snapshot.take()
        && receive_authoritative(s, items, Some(fence))
    {
        changed = true;
    }
    if let Some((copied_id, until)) = &s.transcript_display.queue.copied {
        let exists = s
            .transcript_display
            .queue
            .items
            .iter()
            .any(|item| item.id == *copied_id);
        if !exists || tx.clock() >= *until {
            s.transcript_display.queue.copied = None;
            s.revision += 1;
            changed = true;
        } else {
            tx.wake_at(*until);
        }
    }
    if let Some(error) = s.transcript_display.queue.announce_error.take() {
        layout::announce_alert(tx, t(error));
        changed = true;
    }
    let Some(job) = &s.transcript_display.queue.busy else {
        return changed;
    };
    let result = match job.returned.try_recv() {
        Ok(result) => Some(result),
        Err(codenomad_client::TryRecvError::Closed) => None,
        Err(codenomad_client::TryRecvError::Empty) => return changed,
    };
    let job_suspended = job.suspended;
    let draft_unchanged =
        job.draft_at_start == super::message_actions::draft_snapshot(&s.draft, &s.composer);
    let same_session = s
        .transcript_display
        .queue
        .backend
        .as_ref()
        .is_some_and(|current| same_conversation(&job.owner, current));
    s.transcript_display.queue.busy = None;
    if !same_session {
        return true;
    }
    match result {
        Some(Ok(outcome)) => {
            // Advance the publication fence before applying the local mutation so already-queued
            // older snapshots cannot undo the settled change or resurrect a canceled row.
            let epoch = s.transcript_display.queue.advance_mutation_epoch();
            request_sync(s, epoch, tx);
            match outcome {
                Outcome::UpdatedDelivery { id, delivery } => {
                    crate::composer::confirm_unconfirmed_id(s, &id);
                    if let Some(item) = s
                        .transcript_display
                        .queue
                        .items
                        .iter_mut()
                        .find(|item| item.id == id)
                    {
                        item.delivery = delivery;
                    }
                    s.revision += 1;
                }
                Outcome::Edited { id, text } => {
                    crate::composer::confirm_unconfirmed_id(s, &id);
                    let next: Vec<_> = s
                        .transcript_display
                        .queue
                        .items()
                        .iter()
                        .filter(|item| item.id != id)
                        .cloned()
                        .collect();
                    let replay_replacement = s
                        .transcript_display
                        .reading()
                        .queue_replay_replacement(s.transcript_display.queue.items(), &next);
                    s.transcript_display.queue.items = next;
                    s.transcript_display
                        .reading_mut()
                        .note_queue_layout_change(replay_replacement);
                    s.revision += 1;
                    // Text typed while the prompt was being withdrawn stays; the prompt waits
                    // in the recovery slot instead.
                    if !job_suspended
                        && draft_unchanged
                        && !s.screen.is_launcher()
                        && !s.composer.device.busy()
                    {
                        s.transcript_display.queue.saved_edit = None;
                        restore_draft(s, &text, tx);
                    } else {
                        s.transcript_display.queue.saved_edit = Some(text);
                    }
                }
                Outcome::Removed { id } => {
                    crate::composer::confirm_unconfirmed_id(s, &id);
                    let next: Vec<_> = s
                        .transcript_display
                        .queue
                        .items()
                        .iter()
                        .filter(|item| item.id != id)
                        .cloned()
                        .collect();
                    let replay_replacement = s
                        .transcript_display
                        .reading()
                        .queue_replay_replacement(s.transcript_display.queue.items(), &next);
                    s.transcript_display.queue.items = next;
                    s.transcript_display
                        .reading_mut()
                        .note_queue_layout_change(replay_replacement);
                    s.revision += 1;
                }
            }
        }
        Some(Err(err)) => {
            let key = if err.is::<InboxUnavailable>() {
                "session.messageActions.serverUnavailable"
            } else {
                "promptQueue.error.message"
            };
            mutation_failed(s, key, tx);
        }
        None => {
            mutation_failed(s, "promptQueue.error.message", tx);
        }
    }
    true
}

fn mutation_failed(s: &mut State, key: &'static str, tx: &mut Tx) {
    s.revision += 1;
    let queue = &s.transcript_display.queue;
    let epoch = queue.mutation_epoch;
    let item_visible = queue.error_item.as_deref().is_some_and(|id| {
        s.transcript_display
            .reading()
            .row_end_is_visible(id, s.tool_diff_preferences.history_bounds.get())
    });
    if !item_visible {
        s.transcript_display.queue.error_item = None;
    }
    s.transcript_display.queue.error = Some(key);
    request_sync(s, epoch, tx);
    layout::announce_alert(tx, t(key));
}

pub(super) fn message(s: &State, item: &QueuedPrompt, touch: bool) -> El {
    let id = &item.id;
    let timestamp = item
        .created
        .and_then(|ms| format_message_timestamp(ms as f64, locale()));
    let badge = Some(match item.delivery {
        Delivery::Queue => transcript::queued_badge(t("messageItem.status.queued"))
            .key(format!("queued-badge-{id}")),
        Delivery::Steer => transcript::queued_badge(t("promptQueue.delivery.steer"))
            .key(format!("steer-badge-{id}")),
    });
    let focused = s
        .transcript_display
        .focused_key()
        .and_then(focused_action_owner)
        == Some(id.as_str());
    let reveal = touch || message_actions::queued_actions_open(s, id) || focused;
    let header = transcript::message_header_with_status(
        true,
        t("messageItem.speaker.you"),
        timestamp.as_deref(),
        badge,
        message_actions::queued_actions(s, item),
        reveal,
    );
    let mut view = transcript::message_card(id.clone(), true, header);
    if !item.text.is_empty() {
        let key = format!("body-{id}");
        let text_claimed = std::cell::Cell::new(false);
        view = view.child(super::reading::passage(
            s,
            markdown::with_prose_accent(ProseAccent::User, || {
                document::prose_claimed(
                    s,
                    id,
                    key.clone(),
                    &item.text,
                    false,
                    None,
                    Some(&text_claimed),
                )
            }),
            id,
            key,
            None,
            None,
        ));
    }
    let mut files = Vec::new();
    for part in &item.parts {
        match part {
            Part::Skill(skill) => view = view.child(super::attachments::skill_chip(skill)),
            Part::File(file) => files.push(super::attachments::file_chip_static(s, file)),
            _ => {}
        }
    }
    if !files.is_empty() {
        view = view.child(attachment::attachments_row().children(files));
    }
    let queue = &s.transcript_display.queue;
    if let Some(error) = queue.error
        && queue.error_item.as_deref() == Some(id)
    {
        view = view.child(error_view(error));
    }
    view
}

pub(super) fn focused_action_owner(key: &str) -> Option<&str> {
    key.strip_prefix("queued-copy-")
        .or_else(|| key.strip_prefix("queued-delivery-"))
        .or_else(|| key.strip_prefix("queued-edit-"))
        .or_else(|| key.strip_prefix("queued-remove-"))
        .or_else(|| {
            key.strip_prefix("queued-actions-")?
                .strip_suffix(":trigger")
        })
}

fn recovery_preview(saved: &str) -> String {
    let mut snippet = String::new();
    let mut chars = 0usize;
    let mut truncated = false;
    for word in saved.split_whitespace() {
        if !snippet.is_empty() {
            if chars + 1 > 120 {
                truncated = true;
                break;
            }
            snippet.push(' ');
            chars += 1;
        }
        for ch in word.chars() {
            if chars >= 120 {
                truncated = true;
                break;
            }
            snippet.push(ch);
            chars += 1;
        }
        if truncated {
            break;
        }
    }
    let label = t("promptQueue.actions.edit");
    let snippet = snippet.trim_end();
    if snippet.is_empty() {
        label.to_owned()
    } else if truncated {
        format!("{label} · {snippet}…")
    } else {
        format!("{label} · {snippet}")
    }
}

pub(in crate::chat) fn recovery(s: &State) -> Option<El> {
    let saved = s.transcript_display.queue.saved_edit.as_ref()?;
    let copy_text = saved.clone();
    let preview = recovery_preview(saved);
    Some(
        col()
            .key("queued-edit-recovery")
            .role("region")
            .label(t("promptQueue.actions.edit"))
            .full_width()
            .separate(Space::Xs)
            .child(form_controls::field_description(&preview).key("queued-edit-preview"))
            .child(
                layout::action_row()
                    .child(
                        layout::button_tx(
                            t("promptQueue.actions.edit"),
                            s.composer.device.busy(),
                            screen::action_tx(&s.input_scope, |s, tx| {
                                if s.composer.device.busy() {
                                    return;
                                }
                                if let Some(text) = s.transcript_display.queue.saved_edit.take() {
                                    restore_draft(s, &text, tx);
                                }
                            }),
                        )
                        .key("queued-edit-restore"),
                    )
                    .child(
                        layout::button_tx(
                            t("messageItem.actions.copy"),
                            false,
                            screen::action_tx(&s.input_scope, move |_, tx| {
                                tx.copy(copy_text.clone());
                            }),
                        )
                        .key("queued-edit-copy"),
                    )
                    .child(
                        layout::button(
                            t("promptQueue.actions.cancelEdit"),
                            false,
                            screen::action(&s.input_scope, |s| {
                                s.transcript_display.queue.saved_edit = None;
                            }),
                        )
                        .key("queued-edit-discard"),
                    ),
            ),
    )
}

pub(in crate::chat) fn error(s: &State) -> Option<El> {
    let queue = &s.transcript_display.queue;
    queue
        .error
        .filter(|_| {
            queue
                .error_item
                .as_deref()
                .and_then(|id| pending_row(s, id))
                .is_none()
        })
        .map(error_view)
}

fn error_view(error: &'static str) -> El {
    rune_theme_codenomad::feedback::inline_error(t(error)).key("queued-prompt-error")
}
