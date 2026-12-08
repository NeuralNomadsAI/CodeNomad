mod reconcile;
#[cfg(test)]
mod reconcile_tests;
mod send;
#[cfg(test)]
mod tests;
mod unconfirmed;

pub use reconcile::{acknowledge, reconcile, settle_pending};
pub(crate) use reconcile::{confirm_shell, confirm_unconfirmed_id, confirmed_rows, observe_shell};
pub(super) use reconcile::{keep_unconfirmed_draft, releasable_prompt};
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
    pub(crate) agent_search: TextEdit,
    pub(crate) thinking_picker: Option<usize>,
    pub(crate) model_picker_active: Option<usize>,
    pub(crate) height_ratio: Option<f32>,
    pub(super) resizing: bool,
    pub(super) resize_start_height: f32,
    pub(super) resize_viewport_height: std::cell::Cell<f32>,
    pub(super) draft_was_empty: std::cell::Cell<bool>,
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
    optimistic_running: Option<String>,
    unconfirmed: Option<UnconfirmedPrompt>,
    rejected_unconfirmed: Option<String>,
    pub(crate) observed_prompts: Vec<String>,
    pub(crate) idle_prompt_proofs:
        std::collections::BTreeMap<String, codenomad_client::recovery::IdlePromptProof>,
    pub(crate) keep_draft_confirm: Option<String>,
    restored_command: Option<(UnconfirmedPrompt, bool)>,
    pub restored: bool,
    pub attachments_missing: bool,
    pub(crate) no_session_bound: bool,
    pub(crate) recall: Option<super::recall::Recall>,
    pub(crate) escape_abort_at: Option<codenomad_client::runtime::Instant>,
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
            agent_search: TextEdit::new(""),
            thinking_picker: None,
            model_picker_active: None,
            height_ratio: None,
            resizing: false,
            resize_start_height: 0.0,
            resize_viewport_height: std::cell::Cell::new(640.0),
            draft_was_empty: std::cell::Cell::new(true),
            sending: None,
            queued_input: None,
            send_error: false,
            deferred_prompt_receipt: None,
            settled_slash: None,
            announce_unconfirmed: false,
            optimistic_ids: Vec::new(),
            optimistic_running: None,
            unconfirmed: None,
            rejected_unconfirmed: None,
            observed_prompts: Vec::new(),
            idle_prompt_proofs: Default::default(),
            keep_draft_confirm: None,
            restored_command: None,
            restored: false,
            attachments_missing: false,
            no_session_bound: false,
            recall: None,
            escape_abort_at: None,
        }
    }
}
impl Owner {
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
            && self.recall.is_none()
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
        if self.optimistic_running.as_deref() == Some(id) {
            self.optimistic_running = None;
        }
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
        if let Some(recall) = &mut self.recall {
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
    pub(crate) fn set_resize_viewport_height(&self, height: f32) {
        if height.is_finite() && height > 0.0 {
            self.resize_viewport_height.set(height);
        }
    }
    pub(crate) fn exit_shell_mode(&mut self) {
        self.agent_picker = None;
        self.agent_search = TextEdit::new("");
        self.thinking_picker = None;
        self.model_picker_active = None;
        if self.shell_mode {
            self.shell_mode = false;
            self.mark_edited();
        }
    }
    pub(crate) fn on_tab_stash(&mut self) {
        self.shell_mode = false;
        self.agent_picker = None;
        self.agent_search = TextEdit::new("");
        self.thinking_picker = None;
        self.model_picker_active = None;
        self.resizing = false;
        self.aside.close_and_reset();
        self.voice.reset();
        self.live_voice.reset();
        self.builtin_slash.reset();
        self.escape_abort_at = None;
        if let Some(send) = &mut self.sending {
            send.stashed = true;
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
    pub(crate) fn observe_prompt_activity(&mut self) {
        self.optimistic_running = None;
    }

    pub(crate) fn rollback_optimistic_running(&mut self, phase: &mut crate::Phase, id: &str) {
        if self.optimistic_running.as_deref() == Some(id) {
            self.optimistic_running = None;
            if phase.running() {
                *phase = send::optimistic_phase(phase, false);
            }
        }
    }

    pub(crate) fn reject_unconfirmed(&mut self, id: &str, failed: bool) {
        if self.unconfirmed_id() == Some(id) {
            self.unconfirmed = None;
            self.rejected_unconfirmed = Some(id.to_owned());
            self.send_error = failed;
            self.announce_unconfirmed = false;
        }
    }

    pub(crate) fn forget_prompt_probe(
        &mut self,
        commands: Option<&codenomad_client::Sender<Command>>,
        attached: bool,
        id: &str,
    ) {
        if (self.idle_prompt_proofs.remove(id).is_some() || attached)
            && let Some(commands) = commands
        {
            let _ = commands.try_send(Command::ForgetPrompt(id.into()));
        }
    }

    pub(crate) fn remove_unconfirmed_row(
        &mut self,
        messages: &mut Vec<crate::history::Row>,
        display: &mut crate::transcript_state::Display,
        reader: Option<&mut crate::chat::reader::Reader>,
        revision: &mut u64,
        id: &str,
    ) {
        if self.is_optimistic(id) {
            self.clear_optimistic(Some(id));
            crate::chat::reader::settle_bookmarks(display, reader, id, None);
            messages.retain(|row| row.id != id);
            display.note_session_candidates_changed();
            *revision += 1;
        }
    }
    pub(crate) fn unconfirmed_was_rejected(&self, id: &str) -> bool {
        self.rejected_unconfirmed.as_deref() == Some(id)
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
        if let Some(recall) = &mut self.recall {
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
            return true;
        }
        false
    }
    pub(crate) fn mark_edited(&mut self) {
        self.send_error = false;
        if let Some(send) = &mut self.sending {
            send.clear_retained();
        }
        if self.recall.is_none() {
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
    command: Option<CommandAttempt>,
    edited: bool,
    stashed: bool,
    recallable: bool,
    received: bool,
}

impl PendingSend {
    fn clear_retained(&mut self) {
        self.edited = true;
        self.edit = TextEdit::default();
        self.draft = Draft::default();
    }
}
