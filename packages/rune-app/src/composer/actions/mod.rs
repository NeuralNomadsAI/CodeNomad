mod reconcile;
#[cfg(test)]
mod reconcile_tests;
pub(in crate::composer) mod recover_draft;
mod send;
#[cfg(test)]
mod tests;
mod unconfirmed;

pub(super) use reconcile::return_focus;
pub use reconcile::{acknowledge, reconcile, settle_pending};
pub(crate) use reconcile::{confirm_shell, confirm_unconfirmed_id, confirmed_rows, observe_shell};
pub use send::{can_send, send};
pub(crate) use send::{
    cancel_queued_input, command_held, current_session_instructions, interrupt, poll_queued_input,
    refuse_send, send_button, send_voice_prompt,
};
pub(super) use send::{follow_up_delivery, refuse_send_if_transport_failed};
pub(crate) use unconfirmed::UnconfirmedPrompt;

use super::{
    command_receipts,
    command_receipts::{CommandAttempt, CommandKind},
    draft::{Attachment, Draft},
};
use crate::{
    State,
    transport::{Command, PromptOutcome},
};
use rune::edit::TextEdit;

/// Fallback viewport height used for composer resize clamping before a layout pass measures the host.
const FALLBACK_RESIZE_VIEWPORT_HEIGHT: f32 = 640.0;

#[derive(Clone, Copy)]
pub(crate) struct ChatHooks {
    pub(crate) reconcile: fn(&mut State),
    pub(crate) confirm_unconfirmed_id: fn(&mut State, &str) -> bool,
    pub(crate) acknowledge: fn(&mut State, &str, PromptOutcome),
    pub(crate) observe_shell: fn(&mut State, &str),
    pub(crate) settle_pending: fn(&mut State, PromptOutcome),
    pub(crate) prune_stale_recall: fn(&mut State) -> bool,
    pub(crate) record_undo_prefill: fn(&mut State),
    pub(crate) clear_undo_prefill: fn(&mut State),
    pub(crate) insert_literal_block: fn(&mut State, String, &mut rune::Tx) -> bool,
    #[cfg(target_arch = "wasm32")]
    pub(crate) poll_menu: fn(&mut State, &mut rune::Tx) -> bool,
}

pub struct Owner {
    pub device: super::device::Device,
    pub draft: Draft,
    pub picker: super::picker::Picker,
    pub menu: rune_theme_codenomad::action_menu::State<State>,
    pub(crate) aside: super::btw::Aside,
    pub(crate) voice: super::speech::Voice,
    pub(crate) live_voice: super::live_voice::LiveVoice,
    pub(crate) builtin_slash: super::slash_builtin::BuiltinSlash,
    pub shell_mode: bool,
    pub(crate) agent_picker: Option<usize>,
    pub(super) agent_picker_id: Option<String>,
    pub(crate) agent_search: TextEdit,
    pub(crate) agents_refresh: super::agents_refresh::AgentsRefresh,
    pub(crate) pre_session: super::pre_session::PreSession,
    pub(crate) thinking_picker: Option<usize>,
    pub(crate) model_picker_active: Option<usize>,
    pub(super) model_picker_id: Option<(String, String)>,
    pub(super) model_picker_cache: std::cell::RefCell<Option<super::model_picker::CatalogCache>>,
    pub(crate) height_ratio: Option<f32>,
    pub(super) resize_drag: rune_theme_codenomad::shell::SplitterDrag,
    pub(super) resize_restore_ratio: Option<f32>,
    pub(super) resize_viewport_height: std::cell::Cell<f32>,
    pub(crate) draft_was_empty: std::cell::Cell<bool>,
    pub(crate) running_revision: u64,
    sending: Option<PendingSend>,
    queued_input: Option<(
        codenomad_client::Sender<Command>,
        Command,
        codenomad_client::runtime::Instant,
    )>,
    pub send_error: bool,
    pub(crate) deferred_prompt_receipt: Option<(String, PromptOutcome)>,
    settled_slash: Option<(String, bool)>,
    pub(crate) announce_unconfirmed: bool,
    optimistic_ids: Vec<String>,
    unconfirmed: Option<UnconfirmedPrompt>,
    draft_check: recover_draft::Check,
    restored_command: Option<(UnconfirmedPrompt, bool)>,
    pub restored: bool,
    owes_focus: bool,
    pub attachments_missing: bool,
    pub(crate) no_session_bound: bool,
    pub(crate) recall: Option<super::recall::Recall>,
    pub(crate) escape_abort_at: Option<codenomad_client::runtime::Instant>,
    undo_prefill: Option<UndoPrefill>,
    draft_tracker: DraftTracker,
}

#[derive(Default)]
struct DraftTracker {
    epoch: u64,
    range: (usize, usize),
    text_len: usize,
    history_len: (usize, usize),
    attachments_len: usize,
    shell_mode: bool,
    recall_id: Option<i64>,
    attachments_missing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct UndoPrefill {
    session: Option<(String, String)>,
    text: String,
}

fn undo_prefill_session(s: &State) -> Option<(String, String)> {
    let backend = s
        .composer
        .picker
        .backend()
        .or_else(|| s.transcript_display.messages.backend())?;
    if backend.workspace.is_empty() || backend.session.is_empty() {
        return None;
    }
    Some((backend.workspace.clone(), backend.session.clone()))
}

pub(crate) fn record_undo_prefill(s: &mut State) {
    s.composer.undo_prefill = (!s.draft.text.is_empty()).then(|| UndoPrefill {
        session: undo_prefill_session(s),
        text: s.draft.text.clone(),
    });
}

pub(crate) fn clear_undo_prefill(s: &mut State) {
    let Some(prefill) = s.composer.undo_prefill.take() else {
        return;
    };
    if prefill.session != undo_prefill_session(s)
        || s.draft.text != prefill.text
        || !s.composer.draft.attachments.is_empty()
        || s.composer.attachments_missing
        || super::recall::is_active(s)
        || s.composer.device.busy()
        || s.composer_editing_locked()
    {
        return;
    }
    s.composer.exit_shell_mode();
    s.draft.clear();
    s.composer.draft_was_empty.set(true);
    s.composer.mark_edited();
    s.composer.bump_draft_epoch(&s.draft);
    s.composer
        .picker
        .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
    super::capture_workspace(s);
}
impl Default for Owner {
    fn default() -> Self {
        Self {
            device: Default::default(),
            draft: Default::default(),
            picker: Default::default(),
            menu: Default::default(),
            aside: Default::default(),
            voice: Default::default(),
            live_voice: Default::default(),
            builtin_slash: Default::default(),
            shell_mode: false,
            agent_picker: None,
            agent_picker_id: None,
            agent_search: TextEdit::new(""),
            agents_refresh: Default::default(),
            pre_session: Default::default(),
            thinking_picker: None,
            model_picker_active: None,
            model_picker_id: None,
            model_picker_cache: std::cell::RefCell::new(None),
            height_ratio: None,
            resize_drag: rune_theme_codenomad::shell::SplitterDrag::default(),
            resize_restore_ratio: None,
            resize_viewport_height: std::cell::Cell::new(FALLBACK_RESIZE_VIEWPORT_HEIGHT),
            draft_was_empty: std::cell::Cell::new(true),
            running_revision: 0,
            sending: None,
            queued_input: None,
            send_error: false,
            deferred_prompt_receipt: None,
            settled_slash: None,
            announce_unconfirmed: false,
            optimistic_ids: Vec::new(),
            unconfirmed: None,
            draft_check: Default::default(),
            restored_command: None,
            restored: false,
            owes_focus: false,
            attachments_missing: false,
            no_session_bound: false,
            recall: None,
            escape_abort_at: None,
            undo_prefill: None,
            draft_tracker: DraftTracker::default(),
        }
    }
}
impl Owner {
    fn active_recall(&self) -> Option<&super::recall::Recall> {
        self.recall
            .as_ref()
            .filter(|recall| recall.matches_binding(&self.picker))
    }

    fn active_recall_mut(&mut self) -> Option<&mut super::recall::Recall> {
        if self
            .recall
            .as_ref()
            .is_some_and(|recall| !recall.matches_binding(&self.picker))
        {
            self.recall = None;
        }
        self.recall.as_mut()
    }

    pub(crate) fn sync_draft_epoch(&mut self, draft: &TextEdit) -> u64 {
        let range = draft.range();
        let text_len = draft.text.len();
        let history_len = draft.history_len();
        let attachments_len = self.draft.attachments.len();
        let shell_mode = self.shell_mode;
        let recall_id = self.active_recall().map(super::recall::Recall::id);
        let attachments_missing = self.attachments_missing;
        let tracker = &mut self.draft_tracker;
        if tracker.range != range
            || tracker.text_len != text_len
            || tracker.history_len != history_len
            || tracker.attachments_len != attachments_len
            || tracker.shell_mode != shell_mode
            || tracker.recall_id != recall_id
            || tracker.attachments_missing != attachments_missing
        {
            tracker.epoch = tracker.epoch.wrapping_add(1);
            tracker.range = range;
            tracker.text_len = text_len;
            tracker.history_len = history_len;
            tracker.attachments_len = attachments_len;
            tracker.shell_mode = shell_mode;
            tracker.recall_id = recall_id;
            tracker.attachments_missing = attachments_missing;
        }
        tracker.epoch
    }

    pub(crate) fn bump_draft_epoch(&mut self, draft: &TextEdit) -> u64 {
        let recall_id = self.active_recall().map(super::recall::Recall::id);
        let tracker = &mut self.draft_tracker;
        tracker.epoch = tracker.epoch.wrapping_add(1);
        tracker.range = draft.range();
        tracker.text_len = draft.text.len();
        tracker.history_len = draft.history_len();
        tracker.attachments_len = self.draft.attachments.len();
        tracker.shell_mode = self.shell_mode;
        tracker.recall_id = recall_id;
        tracker.attachments_missing = self.attachments_missing;
        tracker.epoch
    }

    pub fn pending(&self) -> bool {
        self.sending.is_some()
    }
    pub(crate) fn input_waiting(&self) -> bool {
        self.queued_input.is_some()
    }
    pub(crate) fn pending_prompt_id(&self) -> Option<&str> {
        self.sending
            .as_ref()
            .filter(|send| self.queued_input.is_none() && send.command.is_none() && !send.received)
            .map(|send| send.id.as_str())
    }
    pub(crate) fn outgoing_attempt(&self) -> Option<(&str, &'static str)> {
        self.sending.as_ref().map(|send| {
            let role = match send.command.as_ref().map(|command| &command.kind) {
                None => "user",
                Some(CommandKind::Shell { .. }) => "shell",
                Some(CommandKind::Slash { .. }) => "command",
            };
            (send.id.as_str(), role)
        })
    }
    pub(crate) fn pending_input_draft(&self) -> Option<(&TextEdit, &Draft)> {
        self.sending
            .as_ref()
            .filter(|send| !send.edited && !send.received)
            .map(|send| (&send.edit, &send.draft))
    }
    pub(crate) fn pending_command_receipt(&self) -> Option<(&str, String, bool)> {
        let send = self.sending.as_ref()?;
        if self.queued_input.is_some() || send.received {
            return None;
        }
        match &send.command.as_ref()?.kind {
            CommandKind::Slash { name, args } => Some((
                &send.id,
                command_receipts::slash_fingerprint(name, args),
                false,
            )),
            CommandKind::Shell { command } => {
                Some((&send.id, command_receipts::shell_fingerprint(command), true))
            }
        }
    }
    pub(crate) fn settled_command(&self) -> Option<(&str, bool)> {
        self.settled_slash
            .as_ref()
            .map(|(id, accepted)| (id.as_str(), *accepted))
    }
    pub(crate) fn restored_command_matches(
        &self,
        id: &str,
        edit: &TextEdit,
        draft: &Draft,
        missing: bool,
    ) -> bool {
        self.restored_command.as_ref().is_some_and(|(restore, _)| {
            restore.id() == id && restore.matches_live(edit, draft, missing)
        })
    }
    pub(crate) fn holds_shell_draft(&self, edit: &TextEdit, draft: &Draft, missing: bool) -> bool {
        self.restored_command
            .as_ref()
            .is_some_and(|(restore, shell)| *shell && restore.matches_live(edit, draft, missing))
    }
    pub(crate) fn restored_shell_receipt_id(&self) -> Option<&str> {
        self.restored_command
            .as_ref()
            .and_then(|(restore, shell)| shell.then(|| restore.id()))
    }
    pub(crate) fn reject_restored_command(&mut self, edit: &TextEdit, id: &str) {
        if !self
            .restored_command
            .as_ref()
            .is_some_and(|(restore, _)| restore.id() == id)
        {
            return;
        }
        let Some((restore, shell)) = self.restored_command.take() else {
            return;
        };
        if shell
            && self.active_recall_mut().is_none()
            && restore.matches_live(edit, &self.draft, self.attachments_missing)
        {
            self.shell_mode = true;
        }
        self.announce_unconfirmed = false;
        self.send_error = true;
    }
    pub(crate) fn restored_command_state(&self) -> Option<(UnconfirmedPrompt, bool)> {
        self.restored_command.clone()
    }
    pub(crate) fn restore_owned_command_draft(&mut self, id: String, edit: TextEdit, shell: bool) {
        let restore = UnconfirmedPrompt::with_restored_draft(id, edit, self.draft.clone());
        self.restored_command = Some((restore, shell));
    }
    pub(crate) fn restore_command_state(&mut self, state: (UnconfirmedPrompt, bool)) {
        self.restored_command = Some(state);
    }
    pub(crate) fn mark_prompt_received(&mut self, id: &str) {
        if let Some(send) = &mut self.sending
            && send.command.is_none()
            && send.id == id
        {
            send.received = true;
        }
    }
    pub(crate) fn mark_shell_received(&mut self, id: &str) -> bool {
        if self.outgoing_attempt() == Some((id, "shell"))
            && let Some(send) = &mut self.sending
        {
            return !std::mem::replace(&mut send.received, true);
        }
        false
    }
    pub(crate) fn clear_confirmed_command_draft(&mut self, edit: &mut TextEdit, id: &str) -> bool {
        if !self
            .restored_command
            .as_ref()
            .is_some_and(|(restore, _)| restore.id() == id)
        {
            return false;
        }
        let Some((restore, _)) = self.restored_command.take() else {
            return false;
        };
        if let Some(recall) = self.active_recall_mut() {
            if restore.matches_live(recall.edit(), recall.draft(), false) {
                recall.clear_shell_draft();
                return true;
            }
        } else if restore.matches_live(edit, &self.draft, self.attachments_missing) {
            edit.clear();
            self.draft
                .attachments
                .retain(|part| !matches!(part, Attachment::Pasted { .. }));
            self.draft.literal_spans.clear();
            self.draft_was_empty.set(true);
            self.shell_mode = false;
            self.announce_unconfirmed = false;
            self.bump_draft_epoch(edit);
            return true;
        }
        false
    }
    pub fn blocks_navigation(&self) -> bool {
        self.sending.is_some()
    }
    pub(crate) fn blocks_tab_close(&self) -> bool {
        self.sending.is_some() && self.received_shell_id().is_none()
    }
    pub(crate) fn received_shell_id(&self) -> Option<&str> {
        let (id, "shell") = self.outgoing_attempt()? else {
            return None;
        };
        self.sending.as_ref()?.received.then_some(id)
    }
    pub(crate) fn retire_received_shell(&mut self) {
        if self.received_shell_id().is_some() {
            self.sending = None;
        }
    }
    pub(crate) fn editing_locked(&self) -> bool {
        self.sending.as_ref().is_some_and(|send| !send.recallable)
    }
    pub(crate) const fn chat_hooks(&self) -> ChatHooks {
        ChatHooks {
            reconcile,
            confirm_unconfirmed_id,
            acknowledge,
            observe_shell,
            settle_pending,
            prune_stale_recall: super::recall::prune_stale,
            record_undo_prefill,
            clear_undo_prefill,
            insert_literal_block: super::literal::insert_block,
            #[cfg(target_arch = "wasm32")]
            poll_menu: super::menu::poll,
        }
    }
    pub(crate) fn can_insert_text(&self, s: &State) -> bool {
        super::can_insert_text(s)
    }
    pub(crate) fn menu_view(&self, s: &State) -> (rune::El, Option<rune::El>) {
        super::menu::view(s)
    }
    pub(crate) fn view(
        &self,
        s: &State,
        bounds: rune_theme_codenomad::interruption::SessionLayout,
        caret_pins: crate::chat::ComposerCaretPins,
        worktree: Option<rune::El>,
        more: rune::El,
    ) -> rune::El {
        super::view::view(s, bounds, caret_pins, worktree, more)
    }
    pub(crate) fn draft_unchanged_check(&self, draft: &TextEdit) -> Box<dyn Fn(&State) -> bool> {
        let text = draft.text.clone();
        let attachments = self.draft.attachments.clone();
        let shell_mode = self.shell_mode;
        Box::new(move |s: &State| {
            s.draft.text == text
                && s.composer.draft.attachments == attachments
                && s.composer.shell_mode == shell_mode
        })
    }
    pub(crate) fn set_resize_viewport_height(&self, height: Option<f32>) {
        let height = height.unwrap_or(FALLBACK_RESIZE_VIEWPORT_HEIGHT);
        if height.is_finite() && height > 0.0 {
            self.resize_viewport_height.set(height);
        }
    }
    pub(crate) fn exit_shell_mode(&mut self) {
        self.agent_picker = None;
        self.agent_search = TextEdit::new("");
        self.thinking_picker = None;
        self.model_picker_active = None;
        self.pre_session.close_picker();
        if self.shell_mode {
            self.shell_mode = false;
            self.mark_edited();
        }
    }
    pub(crate) fn on_tab_stash(&mut self) {
        self.shell_mode = false;
        self.agents_refresh.on_tab_stash();
        self.agent_picker = None;
        self.agent_search = TextEdit::new("");
        self.thinking_picker = None;
        self.model_picker_active = None;
        self.pre_session.close_picker();
        self.resize_drag.cancel();
        self.resize_restore_ratio = None;
        self.aside.close_and_reset();
        self.voice.reset();
        self.live_voice.reset();
        self.builtin_slash.reset();
        self.escape_abort_at = None;
        self.undo_prefill = None;
        if let Some(send) = &mut self.sending {
            send.stashed = true;
        }
    }
    pub(crate) fn clear_undo_prefill_marker(&mut self) {
        self.undo_prefill = None;
    }
    pub(crate) fn sync_undo_prefill_after_edit(&mut self, draft_text: &str) {
        if self
            .undo_prefill
            .as_ref()
            .is_some_and(|prefill| prefill.text != draft_text)
        {
            self.undo_prefill = None;
        }
    }
    pub fn unconfirmed_id(&self) -> Option<&str> {
        self.unconfirmed.as_ref().map(|send| send.id())
    }
    pub(crate) fn unconfirmed_state(&self) -> Option<&UnconfirmedPrompt> {
        self.unconfirmed.as_ref()
    }
    pub(crate) fn clone_unconfirmed(&self) -> Option<UnconfirmedPrompt> {
        self.unconfirmed.clone()
    }
    pub(crate) fn add_unique_inline_usage(
        &self,
        seen: &mut std::collections::HashSet<usize>,
        include_draft: bool,
    ) -> (usize, usize) {
        let mut files = 0usize;
        let mut bytes = 0usize;
        let mut add = |draft: &Draft| {
            let (f, b) = draft.add_unique_inline_usage(seen);
            files = files.saturating_add(f);
            bytes = bytes.saturating_add(b);
        };
        if include_draft {
            add(&self.draft);
        }
        if let Some(recall) = &self.recall {
            add(recall.draft());
        }
        if let Some(send) = &self.sending {
            add(&send.draft);
        }
        (files, bytes)
    }
    #[cfg(test)]
    pub(crate) fn optimistic_id(&self) -> Option<&str> {
        self.optimistic_ids.last().map(String::as_str)
    }
    pub(crate) fn is_optimistic(&self, id: &str) -> bool {
        self.optimistic_ids.iter().any(|item| item == id)
    }
    pub(crate) fn record_optimistic(&mut self, id: String) {
        if !self.is_optimistic(&id) {
            if self.optimistic_ids.len() >= codenomad_client::inbox::MAX_ITEMS {
                self.optimistic_ids.remove(0);
            }
            self.optimistic_ids.push(id);
        }
    }
    pub(crate) fn replace_optimistic(&mut self, old: &str, new: String) {
        if let Some(slot) = self.optimistic_ids.iter_mut().find(|item| *item == old) {
            *slot = new;
        }
    }
    pub(crate) fn clear_optimistic(&mut self, id: Option<&str>) {
        if let Some(id) = id {
            self.optimistic_ids.retain(|item| item != id);
        } else {
            self.optimistic_ids.clear();
        }
    }
    pub(crate) fn has_confirmed_user_message(
        &self,
        messages: &[crate::history::Row],
        id: &str,
    ) -> bool {
        !self.is_optimistic(id)
            && messages
                .iter()
                .any(|row| row.id == id && row.role == "user")
    }
    pub(crate) fn has_confirmed_prompt(
        &self,
        messages: &[crate::history::Row],
        queued: &[codenomad_client::inbox::QueuedPrompt],
        id: &str,
    ) -> bool {
        self.has_confirmed_user_message(messages, id) || queued.iter().any(|item| item.id == id)
    }
    pub(crate) fn restore_unconfirmed(&mut self, pending: UnconfirmedPrompt) {
        self.unconfirmed = Some(pending);
    }
    pub(crate) fn finish_unconfirmed(&mut self, id: &str, failed: bool) {
        if self.unconfirmed_id() == Some(id) {
            self.unconfirmed = None;
            self.send_error = failed;
            self.announce_unconfirmed = false;
        }
    }
    pub(crate) fn confirm_unconfirmed_matching(
        &mut self,
        draft_edit: &mut TextEdit,
        attempt_id: &str,
    ) -> bool {
        if self.unconfirmed_id() != Some(attempt_id) {
            return false;
        }
        let Some(send) = self.unconfirmed.take() else {
            return false;
        };
        self.send_error = false;
        self.announce_unconfirmed = false;
        if let Some(recall) = self.active_recall_mut() {
            if send.matches_live(recall.edit(), recall.draft(), false) {
                recall.clear_draft();
                return true;
            }
            return false;
        }
        if send.matches_live(draft_edit, &self.draft, self.attachments_missing) {
            draft_edit.clear();
            self.draft = Draft::default();
            self.attachments_missing = false;
            self.bump_draft_epoch(draft_edit);
            return true;
        }
        false
    }
    pub(crate) fn mark_edited(&mut self) {
        self.send_error = false;
        if let Some(send) = &mut self.sending {
            send.clear_retained();
        }
        if self.active_recall_mut().is_none() {
            if let Some(send) = &mut self.unconfirmed {
                send.mark_edited();
            }
            if let Some((restored, _)) = &mut self.restored_command {
                restored.mark_edited();
            }
        }
    }
    #[cfg(test)]
    pub fn pending_text(&self) -> Option<&str> {
        self.sending.as_ref().map(|send| send.edit.text.as_str())
    }
    #[cfg(test)]
    pub(crate) fn expire_queued_input_for_test(&mut self) {
        if let Some((_, _, queued_at)) = &mut self.queued_input {
            *queued_at = codenomad_client::runtime::Instant::now()
                .checked_sub(std::time::Duration::from_secs(60))
                .unwrap_or(*queued_at);
        }
    }
}

struct PendingSend {
    id: String,
    edit: TextEdit,
    draft: Draft,
    optimistic_running: Option<u64>,
    command: Option<CommandAttempt>,
    edited: bool,
    stashed: bool,
    recallable: bool,
    received: bool,
    /// The message field had the keyboard when this left, and nothing on screen moved since.
    refocus: bool,
}

impl Owner {
    /// What is on screen changed: the keyboard is no longer owed to the message field.
    pub(crate) fn forget_focus(&mut self) {
        self.owes_focus = false;
        if let Some(send) = &mut self.sending {
            send.refocus = false;
        }
    }
}

impl PendingSend {
    fn clear_retained(&mut self) {
        self.edited = true;
        self.edit = TextEdit::default();
        self.draft = Draft::default();
    }
}
