use super::{
    command_receipts,
    command_receipts::{CommandAttempt, CommandKind},
    draft::{Attachment, Draft},
};
use crate::{
    Message, Phase, State,
    transport::{Command, PromptOutcome},
    workspace,
};
use codenomad_client::prompt::{Delivery, message_id};
use rune::{Tx, edit::TextEdit};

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
    queued_input: Option<(codenomad_client::Sender<Command>, Command)>,
    pub send_error: bool,
    pub(crate) deferred_prompt_receipt: Option<(String, PromptOutcome)>,
    settled_slash: Option<(String, bool)>,
    pub(crate) announce_unconfirmed: bool,
    optimistic_ids: Vec<String>,
    unconfirmed: Option<UnconfirmedPrompt>,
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
            unconfirmed: None,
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
        self.unconfirmed.as_ref().map(|send| send.id.as_str())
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
    pub(crate) fn reject_unconfirmed(&mut self, id: &str) {
        if self.unconfirmed_id() == Some(id) {
            self.unconfirmed = None;
            self.send_error = true;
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
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct UnconfirmedPrompt {
    id: String,
    text_len: usize,
    text_hash: u64,
    attachments_len: usize,
    attachments_hash: u64,
    saved_parts_fingerprint: Option<(usize, u64)>,
    missing_device_fingerprint: Option<(usize, u64)>,
    had_device_attachments: bool,
    edited: bool,
}
impl UnconfirmedPrompt {
    fn from_send(send: &PendingSend) -> Self {
        let (text_len, text_hash) = hash_text(&send.edit.text);
        let (attachments_len, attachments_hash) =
            hash_attachments(&send.edit, &send.draft.attachments);
        let saved_parts = super::draft_storage::SavedParts::capture(&send.draft, false, &send.edit);
        let saved_parts_fingerprint = saved_parts.as_ref().map(|parts| parts.fingerprint());
        Self {
            id: send.id.clone(),
            text_len,
            text_hash,
            attachments_len,
            attachments_hash,
            saved_parts_fingerprint,
            missing_device_fingerprint: saved_parts.map(|parts| parts.missing_device_fingerprint()),
            had_device_attachments: send.draft.inline_usage().0 > 0,
            edited: send.edited,
        }
    }
    pub(crate) fn locked(id: String) -> Self {
        Self {
            id,
            text_len: 0,
            text_hash: 0,
            attachments_len: 0,
            attachments_hash: 0,
            saved_parts_fingerprint: None,
            missing_device_fingerprint: None,
            had_device_attachments: false,
            edited: true,
        }
    }
    pub(crate) fn with_restored_draft(id: String, edit: TextEdit, draft: Draft) -> Self {
        Self::from_send(&PendingSend {
            id,
            edit,
            draft,
            was_running: false,
            command: None,
            edited: false,
            stashed: false,
            recallable: false,
            received: false,
        })
    }
    #[cfg(test)]
    pub(crate) fn fixture_unedited_text(id: String, text: &str) -> Self {
        let (text_len, text_hash) = hash_text(text);
        let edit = TextEdit::new(text);
        let draft = super::draft::Draft::default();
        let (attachments_len, attachments_hash) = hash_attachments(&edit, &draft.attachments);
        Self {
            id,
            text_len,
            text_hash,
            attachments_len,
            attachments_hash,
            saved_parts_fingerprint: None,
            missing_device_fingerprint: None,
            had_device_attachments: false,
            edited: false,
        }
    }
    pub(crate) fn id(&self) -> &str {
        &self.id
    }
    pub(crate) fn is_edited(&self) -> bool {
        self.edited
    }
    pub(crate) fn mark_edited(&mut self) {
        self.edited = true;
    }
    pub(crate) fn matches_live(&self, edit: &TextEdit, draft: &Draft, missing: bool) -> bool {
        if self.edited || (self.text_len, self.text_hash) != hash_text(&edit.text) {
            return false;
        }
        if (self.attachments_len, self.attachments_hash)
            == hash_attachments(edit, &draft.attachments)
        {
            return true;
        }
        // A missing-device projection can still belong to the same submitted draft.
        self.had_device_attachments
            && draft.inline_usage().0 == 0
            && super::draft_storage::SavedParts::capture(draft, true, edit)
                .map(|parts| parts.fingerprint())
                == self.missing_device_fingerprint
            && (missing || self.missing_device_fingerprint.is_some())
    }
    pub(crate) fn matches_saved(
        &self,
        text: Option<&str>,
        parts: Option<&super::draft_storage::SavedParts>,
        has_attachment_draft: bool,
    ) -> bool {
        if self.edited {
            return false;
        }
        let text = text.unwrap_or("");
        if (self.text_len, self.text_hash) != hash_text(text) {
            return false;
        }
        if has_attachment_draft != self.saved_parts_fingerprint.is_some() {
            return false;
        }
        parts.map(super::draft_storage::SavedParts::fingerprint) == self.saved_parts_fingerprint
    }
}
fn hash_text(text: &str) -> (usize, u64) {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    (text.len(), hasher.finish())
}
fn hash_attachments(edit: &TextEdit, attachments: &[super::draft::Attachment]) -> (usize, u64) {
    use super::draft::Attachment;
    use std::collections::BTreeSet;
    use std::hash::{DefaultHasher, Hash, Hasher};
    let pasted: BTreeSet<_> = super::long_paste::active_tokens(edit)
        .map(|(_, id)| id)
        .collect();
    let mut hasher = DefaultHasher::new();
    let mut count = 0usize;
    for item in attachments {
        match item {
            Attachment::Pasted { id, text } if pasted.contains(id) => {
                count += 1;
                0u8.hash(&mut hasher);
                id.hash(&mut hasher);
                text.hash(&mut hasher);
            }
            Attachment::Pasted { .. } => continue,
            Attachment::Device {
                name,
                mime,
                bytes,
                token,
            } => {
                count += 1;
                1u8.hash(&mut hasher);
                name.hash(&mut hasher);
                mime.hash(&mut hasher);
                bytes.len().hash(&mut hasher);
                bytes.as_ref().hash(&mut hasher);
                token.hash(&mut hasher);
            }
            Attachment::Project {
                name,
                path,
                uri,
                directory,
            } => {
                count += 1;
                2u8.hash(&mut hasher);
                name.hash(&mut hasher);
                path.hash(&mut hasher);
                uri.hash(&mut hasher);
                directory.hash(&mut hasher);
            }
            Attachment::Path(path) => {
                count += 1;
                3u8.hash(&mut hasher);
                path.hash(&mut hasher);
            }
            Attachment::Agent(name) => {
                count += 1;
                4u8.hash(&mut hasher);
                name.hash(&mut hasher);
            }
            Attachment::Skill { id, name } => {
                count += 1;
                5u8.hash(&mut hasher);
                id.hash(&mut hasher);
                name.hash(&mut hasher);
            }
        }
    }
    count.hash(&mut hasher);
    (count, hasher.finish())
}
struct PendingSend {
    id: String,
    edit: TextEdit,
    draft: Draft,
    was_running: bool,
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

pub(crate) fn command_held(s: &State) -> bool {
    (!s.composer.shell_mode
        && s.composer.holds_shell_draft(
            &s.draft,
            &s.composer.draft,
            s.composer.attachments_missing,
        ))
        || command_receipts::repeats_unconfirmed(s)
        || s.command_receipts.full()
            && (s.composer.shell_mode
                || s.composer.picker.selected_command(&s.draft.text).is_some())
}

pub fn can_send(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return false;
    }
    if s.pending_auto_session.is_some() {
        return false;
    }
    if s.no_session_composer_active() {
        return super::auto_session::can_send_no_session(s);
    }
    if !s.composer.shell_mode {
        if let Some(args) = super::btw::parse_btw(&s.draft.text) {
            return super::btw::can_launch(s)
                && (args.trim().is_empty() || !s.composer.aside.pending())
                && !s.composer.picker.open()
                && !s.composer.device.busy()
                && !s.composer.attachments_missing
                && s.agent.as_ref().is_none_or(|a| !a.blocks_prompt(false));
        }
        if super::slash_builtin::BuiltinKind::parse(&s.draft.text).is_some()
            && s.composer.picker.selected_command(&s.draft.text).is_none()
        {
            return super::slash_builtin::can_run(s)
                && !s.composer.picker.open()
                && !s.composer.device.busy()
                && !s.composer.attachments_missing
                && s.agent.as_ref().is_none_or(|a| !a.blocks_prompt(false));
        }
    }
    let payload_ready = if s.composer.shell_mode {
        s.composer.draft.can_send_shell(&s.draft)
    } else {
        !s.composer.picker.command_pending(&s.draft.text)
            && (s.composer.picker.attachments_supported()
                || !s.composer.draft.requires_attachment_support())
            && s.composer.draft.can_send(&s.draft)
    };
    let stream_disconnected =
        s.stream_offline && matches!(s.phase, Phase::StreamDisconnected { .. });
    (stream_disconnected || matches!(s.phase, Phase::Ready | Phase::Streaming))
        && !s
            .screen
            .launcher()
            .is_some_and(crate::launcher::Launcher::blocks_prompt)
        && !s.history_detached
        && !s.status_permissions.settling()
        && !crate::git::placement_unconfirmed(s)
        && s.reader
            .as_ref()
            .is_none_or(|reader| !reader.blocks_send_while(s.stream_offline))
        && s.composer.sending.is_none()
        && !s.transcript_display.messages.pending()
        && !s.composer.picker.open()
        && !s.composer.device.busy()
        && !s.composer.attachments_missing
        && s.composer.unconfirmed.is_none()
        && !workspace::has_unconfirmed(s)
        && !command_held(s)
        && !workspace::prompt_receipts_full(s)
        && !command_receipts::repeats(s)
        && payload_ready
        && s.commands.as_ref().is_some_and(|tx| !tx.is_closed())
        && s.agent
            .as_ref()
            .is_none_or(|a| !a.blocks_prompt(stream_disconnected))
}

pub(crate) fn refuse_send(s: &mut State) {
    if s.composer.pending()
        || s.composer.unconfirmed.is_some()
        || workspace::has_unconfirmed(s)
        || workspace::prompt_receipts_full(s)
        || command_held(s)
    {
        return;
    }
    s.composer.send_error = true;
    eprintln!("Composer submission failed locally");
}

pub(super) fn refuse_send_if_transport_failed(s: &mut State) {
    if matches!(s.phase, Phase::Failed) {
        refuse_send(s);
    }
}

pub(crate) fn send_button(s: &mut State, tx: &mut Tx) {
    if can_send(s) {
        send(s, tx, false);
    } else {
        refuse_send_if_transport_failed(s);
    }
}

fn enqueue_input(s: &mut State, command: Command) -> bool {
    let Some(pipe) = &s.commands else {
        return false;
    };
    match pipe.try_send(command) {
        Ok(()) => true,
        Err(error) if error.is_full() => {
            // Only one composer submission can wait; refreshes share the bounded command pipe.
            s.composer.queued_input = Some((pipe.clone(), error.into_inner()));
            (s.wake)();
            true
        }
        Err(_) => false,
    }
}

pub(crate) fn poll_queued_input(s: &mut State, tx: &mut Tx) -> bool {
    let Some((pipe, command)) = s.composer.queued_input.take() else {
        return false;
    };
    if s.commands
        .as_ref()
        .is_some_and(|active| active.same_channel(&pipe))
    {
        match pipe.try_send(command) {
            Ok(()) => return true,
            Err(error) if error.is_full() => {
                s.composer.queued_input = Some((pipe, error.into_inner()));
                tx.wake_after(std::time::Duration::from_millis(16));
                return false;
            }
            Err(_) => {}
        }
    }
    settle_pending(s, PromptOutcome::Rejected);
    true
}

pub(crate) fn cancel_queued_input(s: &mut State) {
    if s.composer.input_waiting() {
        settle_pending(s, PromptOutcome::Rejected);
        s.composer.send_error = false;
        workspace::capture(s);
    }
}

pub(crate) fn interrupt(s: &mut State, _: &mut Tx) {
    if let Some(agent) = &mut s.agent {
        agent.stop();
        cancel_queued_input(s);
    }
}

pub(crate) fn current_session_instructions(
    s: &State,
) -> codenomad_client::session_instructions::SessionInstructions {
    codenomad_client::session_instructions::SessionInstructions {
        voice_mode: crate::chat::speech::is_conversation_mode(s),
        default_worktree_directory: crate::git::default_worktree_directory(s),
    }
}

/// Dispatches a message submitted by the Live Voice Conversation `send_to_agent` tool
/// without clobbering the user's current composer draft.
pub(crate) fn send_voice_prompt(
    s: &mut State,
    raw_text: &str,
) -> Result<&'static str, &'static str> {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return Err("Empty message.");
    }
    if s.screen.is_launcher()
        || s.no_session_composer_active()
        || s.history_detached
        || !matches!(s.phase, Phase::Ready | Phase::Streaming)
        || s.composer.sending.is_some()
        || s.composer.unconfirmed.is_some()
        || workspace::has_unconfirmed(s)
        || workspace::prompt_receipts_full(s)
        || s.status_permissions.settling()
        || crate::git::placement_unconfirmed(s)
        || s.agent.as_ref().is_some_and(|a| a.blocks_prompt(false))
    {
        return Err("This conversation cannot accept a message now.");
    }
    let Ok(id) = message_id() else {
        return Err("Failed to allocate message identifier.");
    };
    let was_running = s.phase.running();
    let delivery = follow_up_delivery(was_running, crate::settings::queues_follow_ups(s), false);
    let prompt = codenomad_client::prompt::Prompt {
        id: Some(id.clone()),
        text: trimmed.to_owned(),
        delivery: was_running.then_some(delivery),
        instructions: Some(current_session_instructions(s)),
        ..Default::default()
    };
    // Voice tools have no editable draft to restore if local admission is revoked.
    if !s
        .commands
        .as_ref()
        .is_some_and(|pipe| pipe.try_send(Command::Prompt(prompt)).is_ok())
    {
        return Err("This conversation cannot accept a message now.");
    }
    s.composer.send_error = false;
    s.composer.sending = Some(PendingSend {
        id,
        edit: TextEdit::default(),
        draft: Draft::default(),
        was_running,
        command: None,
        edited: true,
        stashed: false,
        recallable: true,
        received: false,
    });
    workspace::capture(s);
    Ok(if was_running && delivery == Delivery::Queue {
        "queued"
    } else {
        "submitted"
    })
}

pub fn send(s: &mut State, tx: &mut Tx, alternate: bool) {
    s.composer.agent_picker = None;
    s.composer.thinking_picker = None;
    s.composer.model_picker_active = None;
    if let Some(agent) = s.agent.as_mut() {
        agent.picker = false;
    }
    if s.no_session_composer_active() {
        super::auto_session::start(s, alternate);
        return;
    }
    if !s.composer.shell_mode {
        if let Some(raw_args) = super::btw::parse_btw(&s.draft.text) {
            if !can_send(s) {
                return;
            }
            let question = if raw_args.is_empty() {
                String::new()
            } else {
                let Some(resolved) = s.composer.draft.resolve_args(&s.draft, raw_args) else {
                    refuse_send(s);
                    return;
                };
                resolved
            };
            if super::btw::launch(s, &question, tx) {
                s.draft.clear();
                s.draft.focused = false;
                s.composer
                    .draft
                    .attachments
                    .retain(|part| !matches!(part, super::draft::Attachment::Pasted { .. }));
                s.composer.draft_was_empty.set(true);
                super::recall::restore(s);
                s.composer.picker.reset();
                renew_editor(s, tx);
                workspace::capture(s);
                s.composer.send_error = false;
                s.composer.builtin_slash.notice = None;
            }
            return;
        }
        if let Some((kind, _)) = super::slash_builtin::BuiltinKind::parse(&s.draft.text)
            && s.composer.picker.selected_command(&s.draft.text).is_none()
        {
            if s.composer.picker.open()
                || s.composer.device.busy()
                || s.composer.attachments_missing
                || s.agent.as_ref().is_some_and(|a| a.blocks_prompt(false))
            {
                return;
            }
            if super::slash_builtin::execute(s, kind, tx) {
                let _ = super::recall::record(s, format!("/{}", kind.name()), true);
                s.draft.clear();
                s.composer
                    .draft
                    .attachments
                    .retain(|part| !matches!(part, super::draft::Attachment::Pasted { .. }));
                s.composer.draft_was_empty.set(true);
                super::recall::restore(s);
                s.composer.picker.reset();
                renew_editor(s, tx);
                workspace::capture(s);
                s.composer.send_error = false;
            }
            return;
        }
    }
    if !can_send(s) {
        return;
    }
    let Ok(id) = message_id() else {
        refuse_send(s);
        return;
    };
    if s.composer.shell_mode {
        let Some(command_text) = s.composer.draft.resolve_shell(&s.draft) else {
            refuse_send(s);
            return;
        };
        let Some(target) = super::recall::command_target(s) else {
            refuse_send(s);
            return;
        };
        let attempt = CommandAttempt {
            target,
            kind: CommandKind::Shell {
                command: command_text.clone(),
            },
        };
        let command = Command::Shell {
            attempt: id.clone(),
            command: command_text.clone(),
            instructions: Some(current_session_instructions(s)),
        };
        if !s
            .command_receipts
            .reserve_shell(id.clone(), attempt.clone())
        {
            refuse_send(s);
            return;
        }
        if enqueue_input(s, command) {
            let recallable = super::recall::record_command_attempt(s, &id, command_text);
            s.composer.sending = Some(PendingSend {
                id,
                edit: s.draft.clone(),
                draft: s.composer.draft.clone(),
                was_running: s.phase.running(),
                command: Some(attempt),
                edited: s.composer.recall.is_some(),
                stashed: false,
                recallable,
                received: false,
            });
            s.composer.shell_mode = false;
            s.draft.clear();
            s.composer
                .draft
                .attachments
                .retain(|part| !matches!(part, super::draft::Attachment::Pasted { .. }));
            s.composer.draft_was_empty.set(true);
            super::recall::restore(s);
            s.composer.picker.reset();
            focus_conversation_after_send(s, tx);
            renew_editor(s, tx);
            workspace::capture(s);
            s.composer.send_error = false;
        } else {
            s.command_receipts.release_in_flight(&id);
            refuse_send(s);
        }
        return;
    }
    if let Some((name, text)) = s.composer.picker.selected_command(&s.draft.text) {
        let name = name.to_owned();
        let Some(text) = s.composer.draft.resolve_args(&s.draft, text) else {
            refuse_send(s);
            return;
        };
        let Some(target) = super::recall::command_target(s) else {
            refuse_send(s);
            return;
        };
        let slash = CommandAttempt {
            target,
            kind: CommandKind::Slash {
                name: name.clone(),
                args: text.clone(),
            },
        };
        let command = Command::Slash {
            attempt: id.clone(),
            name: name.clone(),
            text: text.clone(),
            instructions: Some(current_session_instructions(s)),
        };
        if !s.command_receipts.reserve(id.clone()) {
            refuse_send(s);
            return;
        }
        if enqueue_input(s, command) {
            let recallable =
                super::recall::record_command_attempt(s, &id, format!("/{name} {text}"));
            s.composer.picker.remember_command(&name);
            s.composer.sending = Some(PendingSend {
                id,
                edit: s.draft.clone(),
                draft: s.composer.draft.clone(),
                was_running: true,
                command: Some(slash),
                edited: s.composer.recall.is_some(),
                stashed: false,
                recallable,
                received: false,
            });
            s.draft.clear();
            s.composer
                .draft
                .attachments
                .retain(|part| !matches!(part, super::draft::Attachment::Pasted { .. }));
            super::recall::restore(s);
            s.composer.picker.reset();
            focus_conversation_after_send(s, tx);
            renew_editor(s, tx);
            workspace::capture(s);
            s.composer.send_error = false;
        } else {
            s.command_receipts.release_in_flight(&id);
            refuse_send(s);
        }
        return;
    }
    let was_running = s.phase.running();
    let delivery = follow_up_delivery(
        was_running,
        crate::settings::queues_follow_ups(s),
        alternate,
    );
    let queued = delivery == Delivery::Queue;
    let Some((mut prompt, parts)) = s.composer.draft.prepare(&s.draft, &id, delivery) else {
        refuse_send(s);
        return;
    };
    prompt.instructions = Some(current_session_instructions(s));
    let body = prompt.text.clone();
    if !enqueue_input(s, Command::Prompt(prompt)) {
        refuse_send(s);
        return;
    }
    s.composer.send_error = false;
    let recallable = super::recall::record_prompt_attempt(s, &id, body.clone());
    s.composer.sending = Some(PendingSend {
        id: id.clone(),
        edit: s.draft.clone(),
        draft: std::mem::take(&mut s.composer.draft),
        was_running,
        command: None,
        edited: s.composer.recall.is_some(),
        stashed: false,
        recallable,
        received: false,
    });
    s.draft.clear();
    super::recall::restore(s);
    s.composer.picker.reset();
    focus_conversation_after_send(s, tx);
    renew_editor(s, tx);
    if !queued {
        s.composer.record_optimistic(id.clone());
        if let Some(reader) = &mut s.reader {
            reader.clear_sync_undo();
        }
        s.messages.push(
            Message {
                completed: true,
                id,
                role: "user".into(),
                body,
                usage: None,
                parts,
            }
            .into(),
        );
        s.revision += 1;
        s.phase = optimistic_phase(&s.phase, true);
    }
    workspace::capture(s);
}

pub(super) fn follow_up_delivery(running: bool, prefer_queue: bool, alternate: bool) -> Delivery {
    if running && (prefer_queue != alternate) {
        Delivery::Queue
    } else {
        Delivery::Steer
    }
}

fn optimistic_phase(phase: &Phase, running: bool) -> Phase {
    if matches!(phase, Phase::StreamDisconnected { .. }) {
        Phase::StreamDisconnected { running }
    } else if running {
        Phase::Streaming
    } else {
        Phase::Ready
    }
}

#[test]
fn alternate_inverts_the_confirmed_follow_up_only_while_running() {
    for (preferred, alternate, expected) in [
        (false, false, Delivery::Steer),
        (false, true, Delivery::Queue),
        (true, false, Delivery::Queue),
        (true, true, Delivery::Steer),
    ] {
        assert_eq!(follow_up_delivery(true, preferred, alternate), expected);
        assert_eq!(
            follow_up_delivery(false, preferred, alternate),
            Delivery::Steer
        );
    }
}

pub(crate) fn confirmed_rows<'a>(
    reader: Option<&crate::chat::reader::Reader>,
    rows: &'a [crate::history::Row],
) -> &'a [crate::history::Row] {
    if reader.is_some_and(crate::chat::reader::Reader::provisional) {
        &[]
    } else {
        rows
    }
}

pub fn acknowledge(s: &mut State, attempted: &str, outcome: PromptOutcome) {
    if !matches!(outcome, PromptOutcome::Unconfirmed) {
        super::recall::settle_recall(s, attempted);
    }
    // A late exact receipt can settle its own hold even after the composer moved on.
    let command = s.command_receipts.has_attempt(attempted)
        || s.composer.restored_shell_receipt_id() == Some(attempted)
        || s.composer
            .outgoing_attempt()
            .is_some_and(|(id, role)| id == attempted && role != "user");
    let active_target = super::recall::command_target(s);
    let target_matches = s
        .command_receipts
        .target_matches(attempted, active_target.as_ref());
    let rows = confirmed_rows(s.reader.as_ref(), &s.messages);
    let observed = s
        .command_receipts
        .settle(attempted, &outcome, rows, target_matches)
        || s.composer.received_shell_id() == Some(attempted);
    if command && (observed || !matches!(outcome, PromptOutcome::Unconfirmed)) {
        let accepted = observed || matches!(outcome, PromptOutcome::Confirmed(_));
        s.composer.settled_slash = Some((attempted.to_owned(), accepted));
        workspace::finish_saved_command(s, attempted, accepted);
        if accepted {
            s.composer
                .clear_confirmed_command_draft(&mut s.draft, attempted);
        } else {
            s.composer.reject_restored_command(&s.draft, attempted);
        }
    }
    if !s
        .composer
        .sending
        .as_ref()
        .is_some_and(|send| send.id == attempted)
    {
        return;
    }
    let Some(send) = s.composer.sending.take() else {
        return;
    };
    if ((observed || send.received && send.command.is_some())
        && !matches!(outcome, PromptOutcome::Confirmed(_)))
        || (send.command.is_none()
            && (send.received
                || s.composer.has_confirmed_prompt(
                    confirmed_rows(s.reader.as_ref(), &s.messages),
                    s.transcript_display.queue.items(),
                    attempted,
                )))
    {
        super::recall::settle_recall(s, attempted);
        s.composer.clear_optimistic(Some(attempted));
        s.composer.send_error = false;
        s.composer.announce_unconfirmed = false;
        if send.command.is_none() && s.workspace.is_some() {
            workspace::confirm_unconfirmed(s, attempted);
            workspace::capture(s);
        }
        return;
    }
    let may_restore = !send.edited
        && s.composer.recall.is_none()
        && s.draft.text.is_empty()
        && !s.composer.device.busy();
    if let Some(command) = &send.command
        && may_restore
        && matches!(outcome, PromptOutcome::Unconfirmed)
    {
        s.composer.restored_command = Some((
            UnconfirmedPrompt::from_send(&send),
            matches!(command.kind, CommandKind::Shell { .. }),
        ));
    }
    if let Some(command) = send.command {
        let is_shell = matches!(command.kind, CommandKind::Shell { .. });
        if is_shell && matches!(outcome, PromptOutcome::Unconfirmed) {
            if may_restore {
                super::recall::replace_edit(s, send.edit);
                s.composer.draft = send.draft;
                if !send.stashed {
                    s.composer.shell_mode = true;
                }
                s.composer.restored = true;
            }
            s.command_receipts.hold(send.id, command);
            s.composer.announce_unconfirmed = true;
            s.composer.send_error = false;
            return;
        }
        if matches!(
            outcome,
            PromptOutcome::Rejected | PromptOutcome::Unconfirmed
        ) && may_restore
        {
            super::recall::replace_edit(s, send.edit);
            s.composer.draft = send.draft;
            if is_shell && !send.stashed {
                s.composer.shell_mode = true;
            }
            s.composer.restored = true;
        }
        if matches!(outcome, PromptOutcome::Unconfirmed) {
            s.command_receipts.hold(send.id, command);
            s.composer.announce_unconfirmed = true;
        }
        let rejected = matches!(outcome, PromptOutcome::Rejected);
        s.composer.send_error = rejected;
        return;
    }
    if matches!(outcome, PromptOutcome::Unconfirmed) {
        s.composer.send_error = false;
        let unconfirmed = if may_restore && s.composer.draft.attachments.is_empty() {
            let unconfirmed = UnconfirmedPrompt::from_send(&send);
            super::recall::replace_edit(s, send.edit);
            s.composer.draft = send.draft;
            unconfirmed
        } else {
            UnconfirmedPrompt::locked(send.id)
        };
        s.composer.unconfirmed = Some(unconfirmed);
        s.composer.restored = true;
        s.composer.announce_unconfirmed = true;
        workspace::note_unconfirmed(s, attempted);
        return;
    }
    let row = s.messages.iter().position(|row| row.id == attempted);
    if row.is_some()
        && let Some(reader) = &mut s.reader
    {
        reader.clear_sync_undo();
    }
    if let PromptOutcome::Confirmed(confirmed) = outcome {
        s.composer.send_error = false;
        if confirmed != attempted {
            crate::chat::reader::settle_bookmark(s, attempted, Some(&confirmed));
        }
        if let Some(index) = row {
            if confirmed != attempted && s.messages.iter().any(|row| row.id == confirmed) {
                s.composer.clear_optimistic(Some(attempted));
                s.messages.remove(index);
            } else {
                let row = std::sync::Arc::make_mut(&mut s.messages[index]);
                for part in &mut row.parts {
                    let id = match part {
                        crate::content::Part::Skill(skill) => &mut skill.id,
                        crate::content::Part::File(file) => &mut file.id,
                        _ => continue,
                    };
                    if let Some(suffix) = id.strip_prefix(attempted) {
                        *id = format!("{confirmed}{suffix}");
                    }
                }
                row.id = confirmed.clone();
                if s.composer.is_optimistic(attempted) {
                    s.composer.replace_optimistic(attempted, confirmed);
                }
            }
        } else {
            s.composer.clear_optimistic(Some(attempted));
        }
        return;
    }
    s.composer.clear_optimistic(Some(attempted));
    crate::chat::reader::settle_bookmark(s, attempted, None);
    if let Some(index) = row {
        s.messages.remove(index);
    }
    s.composer.send_error = true;
    if may_restore && s.composer.draft.attachments.is_empty() {
        super::recall::replace_edit(s, send.edit);
        s.composer.draft = send.draft;
        s.composer.restored = true;
    }
    if s.phase.running() && !send.was_running {
        s.phase = optimistic_phase(&s.phase, false);
    }
}

pub fn settle_pending(s: &mut State, outcome: PromptOutcome) {
    let outcome = if s.composer.queued_input.take().is_some() {
        PromptOutcome::Rejected
    } else {
        outcome
    };
    if let Some(id) = s.composer.sending.as_ref().map(|send| send.id.clone()) {
        acknowledge(s, &id, outcome);
        if s.workspace.is_some() && std::mem::take(&mut s.composer.restored) {
            workspace::capture(s);
        }
    }
}

pub(crate) fn confirm_unconfirmed_id(s: &mut State, attempt_id: &str) -> bool {
    super::recall::settle_recall(s, attempt_id);
    s.composer.mark_prompt_received(attempt_id);
    let had_local = s.composer.unconfirmed_id() == Some(attempt_id);
    if had_local {
        s.composer
            .confirm_unconfirmed_matching(&mut s.draft, attempt_id);
    }
    let had_workspace = s.workspace.is_some() && (had_local || workspace::has_unconfirmed(s));
    if had_workspace {
        workspace::confirm_unconfirmed(s, attempt_id);
        workspace::capture(s);
    }
    had_local || had_workspace
}

pub(crate) fn confirm_shell(s: &mut State, id: &str) {
    super::recall::settle_recall(s, id);
    s.command_receipts.confirm_shell(id);
    let local_attempt = s.composer.mark_shell_received(id);
    let restored = s.composer.restored_shell_receipt_id() == Some(id);
    if local_attempt || restored {
        s.composer.settled_slash = Some((id.to_owned(), true));
    }
    workspace::finish_saved_command(s, id, true);
    if s.composer.clear_confirmed_command_draft(&mut s.draft, id) || local_attempt {
        workspace::capture(s);
    }
}

pub(crate) fn observe_shell(s: &mut State, id: &str) {
    let target = super::recall::command_target(s);
    if s.composer.outgoing_attempt() == Some((id, "shell"))
        || s.composer.restored_shell_receipt_id() == Some(id)
        || s.command_receipts.target_matches(id, target.as_ref())
    {
        confirm_shell(s, id);
    } else {
        workspace::reconcile_saved_shells(s, Some(id));
    }
}

pub fn reconcile(s: &mut State) {
    workspace::reconcile_saved_shells(s, None);
    let rows = confirmed_rows(s.reader.as_ref(), &s.messages);
    let target = super::recall::command_target(s);
    let ids: std::collections::BTreeSet<_> = s
        .command_receipts
        .confirmed_shells(target.as_ref(), rows)
        .into_iter()
        .chain(
            s.composer
                .outgoing_attempt()
                .filter(|(id, role)| {
                    *role == "shell" && s.composer.received_shell_id() != Some(*id)
                })
                .map(|(id, _)| id)
                .into_iter()
                .chain(s.composer.restored_shell_receipt_id())
                .filter(|id| rows.iter().any(|row| row.role == "shell" && row.id == *id)),
        )
        .map(str::to_owned)
        .collect();
    for id in ids {
        confirm_shell(s, &id);
    }
    let rows = confirmed_rows(s.reader.as_ref(), &s.messages);
    let pending = s
        .composer
        .sending
        .as_ref()
        .filter(|send| send.command.is_none() && !send.received)
        .map(|send| send.id.as_str());
    let attempts = workspace::pending_prompt_ids(s);
    let confirmed: std::collections::BTreeSet<_> = s
        .composer
        .unconfirmed_id()
        .or(pending)
        .into_iter()
        .chain(attempts.iter().map(String::as_str))
        .filter(|id| {
            s.composer
                .has_confirmed_prompt(rows, s.transcript_display.queue.items(), id)
        })
        .map(str::to_owned)
        .collect();
    for id in confirmed {
        confirm_unconfirmed_id(s, &id);
    }
}

fn focus_conversation_after_send(s: &mut State, tx: &mut Tx) {
    if !s.shell.touch() {
        s.draft.focused = false;
        tx.focus("history", false);
    }
}

fn renew_editor(_s: &mut State, _tx: &mut Tx) {
    #[cfg(target_arch = "wasm32")]
    {
        _s.rotate_composer_input();
        if _s.draft.focused {
            _tx.focus_when_shown("composer", false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::draft::Attachment;
    use rune::{Env, Runtime};

    #[test]
    fn sends_attachment_only_and_sets_the_confirmed_identity() {
        let (sender, receiver) = codenomad_client::bounded(1);
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.composer.picker.set_attachments_supported(true);
        s.commands = Some(sender);
        s.composer.draft.attach(Attachment::Skill {
            id: "review".into(),
            name: "Review".into(),
        });
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        assert_eq!(prompt.text, "");
        assert_eq!(prompt.skills[0].id, "review");
        assert!(rt.state.composer.draft.attachments.is_empty());
        let id = prompt.id.unwrap();
        assert_eq!(rt.state.messages[0].id, id);
        acknowledge(
            &mut rt.state,
            "foreign",
            PromptOutcome::Confirmed("other".into()),
        );
        assert_eq!(rt.state.messages[0].id, id);
        acknowledge(
            &mut rt.state,
            &id,
            PromptOutcome::Confirmed("confirmed".into()),
        );
        assert_eq!(rt.state.messages[0].id, "confirmed");
        assert!(
            matches!(&rt.state.messages[0].parts[0], crate::content::Part::Skill(skill) if skill.id == "confirmed-skill-0")
        );
    }

    #[test]
    fn streaming_follow_up_survives_backpressure_and_sends_the_paste_once() {
        let pasted = "one\r\ntwo\r\nthree\r\nfour 🦀";
        for alternate in [false, true] {
            let (sender, receiver) = codenomad_client::bounded(1);
            let mut s = crate::init();
            s.phase = Phase::Streaming;
            sender.try_send(Command::SyncInbox(1)).unwrap();
            s.commands = Some(sender);
            let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
            rt.update(|s, tx| {
                assert!(super::super::long_paste::paste(s, pasted, tx));
                assert_eq!(s.draft.text, "[pasted #1]");
                assert!(can_send(s));
                send(s, tx, alternate);
            });
            for now in [0.1, 60.0, 180.0] {
                rt.frame(now);
                rt.update(|s, tx| {
                    assert!(!poll_queued_input(s, tx));
                    send(s, tx, alternate);
                });
                assert!(rt.state.composer.pending());
                assert!(!rt.state.composer.send_error);
                assert!(rt.state.composer.pending_prompt_id().is_none());
            }
            assert!(matches!(receiver.try_recv(), Ok(Command::SyncInbox(1))));
            rt.update(|s, tx| assert!(poll_queued_input(s, tx)));
            let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
                panic!("expected prompt");
            };
            assert_eq!(prompt.text, pasted.replace("\r\n", "\n"));
            assert!(prompt.files.is_empty());
            assert_eq!(
                prompt.delivery,
                Some(follow_up_delivery(true, false, alternate))
            );
            let id = prompt.id.unwrap();
            assert_eq!(rt.state.composer.pending_prompt_id(), Some(id.as_str()));
            acknowledge(&mut rt.state, &id, PromptOutcome::Confirmed(id.clone()));
            rt.update(|s, tx| assert!(!poll_queued_input(s, tx)));
            assert!(receiver.is_empty());
            assert!(rt.state.draft.text.is_empty());
            assert!(matches!(rt.state.phase, Phase::Streaming));
        }
    }

    #[test]
    fn a_replaced_command_pipe_restores_the_unsubmitted_draft_without_a_receipt_hold() {
        let (sender, old) = codenomad_client::bounded(1);
        sender.try_send(Command::SyncInbox(1)).unwrap();
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.commands = Some(sender);
        s.draft = TextEdit::new("keep this");
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, false));
        let (sender, new) = codenomad_client::bounded(1);
        rt.update(|s, tx| {
            s.commands = Some(sender);
            assert!(poll_queued_input(s, tx));
        });
        assert!(matches!(old.try_recv(), Ok(Command::SyncInbox(1))));
        assert!(old.is_empty() && new.is_empty());
        assert!(rt.state.composer.unconfirmed_id().is_none());
        assert!(rt.state.composer.send_error);
        assert_eq!(rt.state.draft.text, "keep this");
        rt.update(super::super::view::changed);
        assert!(!rt.state.composer.send_error);
    }

    #[test]
    fn cancelling_a_waiting_send_restores_the_draft_without_a_failure_notice() {
        let (sender, receiver) = codenomad_client::bounded(1);
        sender.try_send(Command::SyncInbox(1)).unwrap();
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.commands = Some(sender);
        s.draft = TextEdit::new("one follow-up");
        let mut tx = Tx::default();
        send(&mut s, &mut tx, false);
        assert!(s.composer.input_waiting());
        cancel_queued_input(&mut s);
        assert_eq!(s.draft.text, "one follow-up");
        assert!(!s.composer.pending());
        assert!(!s.composer.send_error);
        assert!(matches!(receiver.try_recv(), Ok(Command::SyncInbox(1))));
        assert!(!poll_queued_input(&mut s, &mut tx));
        assert!(receiver.is_empty());
    }

    #[test]
    fn send_controls_do_not_report_a_failure_when_the_device_is_still_reading() {
        let (sender, receiver) = codenomad_client::bounded(1);
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.commands = Some(sender);
        s.draft = TextEdit::new("keep this");
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            assert!(can_send(s));
            s.composer.device.choosing = true;
            send_button(s, tx);
            send(s, tx, false);
        });
        assert!(receiver.is_empty());
        assert!(!rt.state.composer.send_error);
        assert_eq!(rt.state.draft.text, "keep this");
    }

    #[test]
    fn queue_has_no_echo_and_a_failed_send_preserves_newer_text() {
        let (sender, receiver) = codenomad_client::bounded(1);
        let mut s = crate::init();
        s.phase = Phase::Streaming;
        s.commands = Some(sender);
        s.draft = TextEdit::new("Original");
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, true));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        assert_eq!(prompt.delivery, Some(Delivery::Queue));
        assert_eq!(prompt.resume, Some(false));
        assert!(rt.state.messages.is_empty());
        rt.state.draft = TextEdit::new("Newer");
        let id = prompt.id.unwrap();
        acknowledge(&mut rt.state, &id, PromptOutcome::Rejected);
        assert_eq!(rt.state.draft.text, "Newer");
        assert!(rt.state.composer.send_error);

        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        assert_eq!(prompt.delivery, Some(Delivery::Steer));
        assert_eq!(rt.state.messages.len(), 1);
        acknowledge(&mut rt.state, &prompt.id.unwrap(), PromptOutcome::Rejected);
        assert_eq!(rt.state.draft.text, "Newer");
        assert!(rt.state.messages.is_empty());
    }

    #[test]
    fn ba106_confirmed_prompt_ignores_late_rejection() {
        for (queued, page_changed) in [(false, false), (false, true), (true, false)] {
            let (sender, receiver) = codenomad_client::bounded(1);
            let (out, incoming) = codenomad_client::bounded(2);
            let mut s = crate::init();
            s.phase = if queued {
                Phase::Streaming
            } else {
                Phase::Ready
            };
            s.commands = Some(sender);
            s.incoming = Some(incoming);
            s.draft = TextEdit::new("already sent");
            let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
            rt.update(|s, tx| send(s, tx, queued));
            let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
                panic!("expected prompt")
            };
            let id = prompt.id.unwrap();
            let confirmation = if queued {
                crate::transport::Event::InboxDelta(codenomad_client::inbox::InboxDelta::Removed(
                    id.clone(),
                ))
            } else {
                crate::transport::Event::Message(rt.state.messages[0].as_ref().clone())
            };
            out.try_send(confirmation).unwrap();
            crate::chat::events::poll_chat(&mut rt.state, 64);
            if page_changed {
                out.try_send(crate::transport::Event::History(vec![]))
                    .unwrap();
                crate::chat::events::poll_chat(&mut rt.state, 64);
            }
            out.try_send(crate::transport::Event::PromptAcknowledged {
                attempted: id.clone(),
                outcome: PromptOutcome::Rejected,
            })
            .unwrap();
            crate::chat::events::poll_chat(&mut rt.state, 64);
            assert!(!rt.state.composer.send_error);
            assert!(!rt.state.composer.pending());
            assert!(rt.state.composer.unconfirmed_id().is_none());
            assert!(rt.state.draft.text.is_empty());
            assert_eq!(
                rt.state.messages.iter().any(|row| row.id == id),
                !queued && !page_changed
            );
        }
    }

    #[test]
    fn ba106_repeated_send_during_reconciliation_keeps_the_uncertain_notice() {
        let (sender, receiver) = codenomad_client::bounded(1);
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.commands = Some(sender);
        s.draft = TextEdit::new("hello");
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let id = prompt.id.unwrap();
        acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
        rt.update(|s, tx| send(s, tx, false));
        assert!(receiver.is_empty());
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
        assert!(!rt.state.composer.send_error);
        assert_eq!(rt.state.draft.text, "hello");
    }

    #[test]
    fn ba106_reader_proof_beats_a_rejection_on_the_receipt_lane() {
        for outcome in [
            PromptOutcome::Rejected,
            PromptOutcome::Confirmed("different".into()),
        ] {
            let (sender, commands) = codenomad_client::bounded(1);
            let (out, incoming) = codenomad_client::bounded(1);
            let (mut s, (reader, lane)) = (crate::init(), crate::chat::reader::Reader::open());
            s.phase = Phase::Ready;
            s.commands = Some(sender);
            s.incoming = Some(incoming);
            let generation = reader.generation();
            s.reader = Some(reader);
            s.draft = TextEdit::new("already accepted");
            let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
            rt.update(|s, tx| send(s, tx, false));
            let Command::Prompt(prompt) = commands.try_recv().unwrap() else {
                panic!("expected prompt");
            };
            let id = prompt.id.unwrap();
            out.try_send(crate::transport::Event::PromptAcknowledged {
                attempted: id.clone(),
                outcome,
            })
            .unwrap();
            lane.events
                .try_send((
                    generation,
                    0,
                    crate::transport::Event::Message(rt.state.messages[0].as_ref().clone()),
                ))
                .unwrap();
            crate::chat::events::poll_chat(&mut rt.state, 64);
            assert!(rt.state.draft.text.is_empty());
            assert!(!rt.state.composer.send_error);
            assert!(rt.state.messages.iter().any(|row| row.id == id));
            assert!(!rt.state.messages.iter().any(|row| row.id == "different"));
        }
    }

    #[test]
    fn ba106_editing_recalled_text_does_not_detach_the_uncertain_fresh_draft() {
        let (sender, receiver) = codenomad_client::bounded(1);
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.commands = Some(sender);
        s.draft = TextEdit::new("sent prompt");
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt");
        };
        let id = prompt.id.unwrap();
        acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
        rt.update(|s, tx| {
            assert!(super::super::recall::step(s, true, true, tx));
            s.draft.replace_text("edited recall");
            s.composer.mark_edited();
            confirm_unconfirmed_id(s, &id);
            assert_eq!(s.draft.text, "edited recall");
            super::super::recall::restore(s);
        });
        assert!(rt.state.draft.text.is_empty());
        assert!(rt.state.composer.unconfirmed_id().is_none());
    }

    #[test]
    fn ba106_voice_prompt_waits_for_receipt_and_keeps_the_typed_draft() {
        let (sender, receiver) = codenomad_client::bounded(2);
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.commands = Some(sender);
        s.draft = TextEdit::new("typed draft");
        assert!(send_voice_prompt(&mut s, "via voice").is_ok());
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let id = prompt.id.unwrap();
        assert!(send_voice_prompt(&mut s, "via voice").is_err());
        acknowledge(&mut s, &id, PromptOutcome::Unconfirmed);
        assert!(send_voice_prompt(&mut s, "via voice").is_err());
        assert!(receiver.is_empty());
        assert_eq!(s.draft.text, "typed draft");
        confirm_unconfirmed_id(&mut s, &id);
        assert!(send_voice_prompt(&mut s, "another prompt").is_ok());
        assert_eq!(s.draft.text, "typed draft");
    }

    #[test]
    fn missing_receipt_cannot_replay_and_only_original_native_id_releases_it() {
        let (sender, receiver) = codenomad_client::bounded(1);
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.commands = Some(sender);
        s.draft = TextEdit::new("attempt");
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let id = prompt.id.unwrap();
        let row = rt.state.messages[0].clone();
        acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
        assert_eq!(rt.state.draft.text, "attempt");
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
        // Retaining the local optimistic row must NOT self-confirm the unconfirmed attempt.
        reconcile(&mut rt.state);
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
        rt.state.draft = TextEdit::new("new draft");
        rt.state.messages.push(
            Message {
                id: "other".into(),
                ..row.as_ref().clone()
            }
            .into(),
        );
        reconcile(&mut rt.state);
        rt.update(|s, tx| send(s, tx, false));
        assert!(receiver.try_recv().is_err());
        // Installing an authoritative native page clears optimistic_id and releases the lock.
        crate::chat::reader::install_page(
            &mut rt.state,
            crate::history::Page {
                rows: vec![row],
                older: None,
                newer: None,
                running: false,
                user_file_references: false,
            },
            None,
        );
        assert!(rt.state.composer.unconfirmed.is_none());
        assert!(!rt.state.composer.announce_unconfirmed);
        assert_eq!(rt.state.draft.text, "new draft");
    }

    #[test]
    fn scroll_rollback_after_trimmed_sync_never_confirms_unconfirmed_optimistic_prompt() {
        let (sender, receiver) = codenomad_client::bounded(2);
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.commands = Some(sender);
        s.messages = (0..4)
            .map(|i| {
                Message {
                    id: format!("auth-{i}"),
                    role: "assistant".into(),
                    body: format!("history {i}"),
                    completed: true,
                    usage: None,
                    parts: vec![],
                }
                .into()
            })
            .collect();
        s.draft = TextEdit::new("attempt");
        let (reader, lane) = crate::chat::reader::Reader::open();
        s.reader = Some(reader);
        let mut rt = Runtime::new(s, crate::view, (640.0, 480.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let id = prompt.id.unwrap();
        acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
        assert_eq!(rt.state.composer.optimistic_id(), Some(id.as_str()));
        assert_eq!(rt.state.draft.text, "attempt");

        // Suspend + resume so ReaderSync enters the resuming path, then deliver a trimmed
        // authoritative page that omits both older history and the unconfirmed optimistic prompt.
        rt.update(|s, tx| {
            crate::chat::reader::suspend(s);
            crate::chat::reader::resume(s, tx);
        });
        let kept_rows: Vec<_> = rt.state.messages[2..4].to_vec();
        let generation = rt.state.reader.as_ref().unwrap().generation();
        lane.events
            .try_send((
                generation,
                0,
                crate::transport::Event::ReaderSync {
                    page: crate::history::Page {
                        rows: kept_rows,
                        older: Some("cursor-older".into()),
                        newer: None,
                        running: false,
                        user_file_references: false,
                    },
                    version: 1,
                },
            ))
            .unwrap();
        assert!(crate::chat::events::poll_chat_for_window(
            &mut rt.state,
            64,
            false,
            0.0,
        ));
        assert_eq!(rt.state.composer.optimistic_id(), None);
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));

        // A manual scroll rollback must restore only authoritative rows and keep the prompt locked.
        rt.update(|s, tx| {
            assert!(crate::chat::reader::undo_sync_for_manual_scroll(s, 0, tx));
        });
        assert!(!rt.state.messages.iter().any(|row| row.id == id));
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
        assert_eq!(rt.state.draft.text, "attempt");
        assert!(!can_send(&rt.state));
    }

    #[test]
    fn scroll_rollback_preserves_online_phase_and_reader_send_barrier() {
        let (sender, _receiver) = codenomad_client::bounded(2);
        let (out, incoming) = codenomad_client::bounded(8);
        let mut s = crate::init();
        s.phase = Phase::StreamDisconnected { running: false };
        s.stream_offline = true;
        s.commands = Some(sender);
        s.incoming = Some(incoming);
        s.messages = (0..4)
            .map(|i| {
                Message {
                    id: format!("row-{i}"),
                    role: "assistant".into(),
                    body: format!("message {i}"),
                    completed: true,
                    usage: None,
                    parts: vec![],
                }
                .into()
            })
            .collect();
        s.draft = TextEdit::new("send after reconnect");
        let (reader, lane) = crate::chat::reader::Reader::open();
        s.reader = Some(reader);
        let mut rt = Runtime::new(s, crate::view, (640.0, 480.0), Env::new(false, 1.0));

        rt.update(|s, tx| {
            crate::chat::reader::suspend(s);
            crate::chat::reader::resume(s, tx);
        });
        let trimmed: Vec<_> = rt.state.messages[2..4].to_vec();
        let generation = rt.state.reader.as_ref().unwrap().generation();
        lane.events
            .try_send((
                generation,
                0,
                crate::transport::Event::ReaderSync {
                    page: crate::history::Page {
                        rows: trimmed.clone(),
                        older: Some("cursor-older".into()),
                        newer: None,
                        running: false,
                        user_file_references: false,
                    },
                    version: 1,
                },
            ))
            .unwrap();
        assert!(crate::chat::events::poll_chat_for_window(
            &mut rt.state,
            64,
            false,
            0.0,
        ));
        assert!(rt.state.phase == Phase::Ready);
        assert!(!rt.state.stream_offline);

        // Rolling back the trimmed sync re-arms resume_pending, so sending must remain blocked
        // rather than reviving Phase::StreamDisconnected to bypass the online reader barrier.
        rt.update(|s, tx| {
            assert!(crate::chat::reader::undo_sync_for_manual_scroll(s, 0, tx));
        });
        assert!(rt.state.phase == Phase::Ready);
        assert!(!rt.state.stream_offline);
        assert!(!can_send(&rt.state));

        // Dropping SSE after rollback enters StreamDisconnected (offline send exception applies
        // because the reader is already installed), then AgentHint(true) announces reconnect and
        // must end the offline exception before the replacement ReaderSync clears resume_pending.
        out.try_send(crate::transport::Event::ConnectionLost)
            .unwrap();
        assert!(crate::chat::events::poll_chat_for_window(
            &mut rt.state,
            64,
            false,
            0.0,
        ));
        assert!(matches!(
            rt.state.phase,
            Phase::StreamDisconnected { running: false }
        ));
        assert!(rt.state.stream_offline);
        assert!(can_send(&rt.state));

        // A host SSE preferences invalidation or host SSE reopen before upstream status arrives
        // must not revoke the reader's offline send exception while upstream is still down.
        out.try_send(crate::transport::Event::Preferences(
            codenomad_client::settings::Owner::Config,
        ))
        .unwrap();
        assert!(crate::chat::events::poll_chat_for_window(
            &mut rt.state,
            64,
            false,
            0.0,
        ));
        assert!(rt.state.conversation_stream_connected);
        assert!(can_send(&rt.state));

        out.try_send(crate::transport::Event::AgentHint(true))
            .unwrap();
        assert!(crate::chat::events::poll_chat_for_window(
            &mut rt.state,
            64,
            false,
            0.0,
        ));
        assert!(rt.state.stream_offline);
        assert!(rt.state.conversation_stream_connected);
        assert!(rt.state.reader.as_ref().unwrap().is_resuming());
        assert!(can_send(&rt.state));
        // Even if agent status HTTP read promotes phase to Ready while upstream SSE is still
        // down, the armed reader offline_send exception keeps Send eligible (paging stays gated).
        rt.state.phase = Phase::Ready;
        rt.state.can_older = true;
        assert!(can_send(&rt.state));
        assert!(!crate::chat::reader::older(&mut rt.state));

        // Once upstream reports ready, end the offline send exception while keeping
        // resume_pending armed until the replacement ReaderSync installs.
        out.try_send(crate::transport::Event::UpstreamReady)
            .unwrap();
        assert!(crate::chat::events::poll_chat_for_window(
            &mut rt.state,
            64,
            false,
            0.0,
        ));
        assert!(rt.state.stream_offline);
        assert!(rt.state.reader.as_ref().unwrap().is_resuming());
        assert!(rt.state.reader.as_ref().unwrap().blocks_send());
        assert!(!can_send(&rt.state));
        assert!(!crate::chat::reader::older(&mut rt.state));

        let generation = rt.state.reader.as_ref().unwrap().generation();
        lane.events
            .try_send((
                generation,
                0,
                crate::transport::Event::ReaderSync {
                    page: crate::history::Page {
                        rows: trimmed,
                        older: Some("cursor-older".into()),
                        newer: None,
                        running: false,
                        user_file_references: false,
                    },
                    version: 2,
                },
            ))
            .unwrap();
        assert!(crate::chat::events::poll_chat_for_window(
            &mut rt.state,
            64,
            false,
            0.0,
        ));
        assert!(rt.state.phase == Phase::Ready);
        assert!(!rt.state.stream_offline);
        assert!(!rt.state.reader.as_ref().unwrap().is_resuming());
        assert!(can_send(&rt.state));
    }

    #[test]
    fn direct_mode_keeps_send_eligible_across_reconnect_hint_before_sync() {
        let (sender, _receiver) = codenomad_client::bounded(2);
        let (out, incoming) = codenomad_client::bounded(4);
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.commands = Some(sender);
        s.incoming = Some(incoming);
        s.draft = TextEdit::new("direct send across hint");
        assert!(s.reader.is_none());

        out.try_send(crate::transport::Event::ConnectionLost)
            .unwrap();
        assert!(crate::chat::events::poll_chat(&mut s, 16));
        assert!(matches!(
            s.phase,
            Phase::StreamDisconnected { running: false }
        ));
        assert!(s.stream_offline);
        assert!(!s.conversation_stream_connected);
        assert!(can_send(&s));

        out.try_send(crate::transport::Event::AgentHint(true))
            .unwrap();
        assert!(crate::chat::events::poll_chat(&mut s, 16));
        assert!(matches!(
            s.phase,
            Phase::StreamDisconnected { running: false }
        ));
        assert!(s.stream_offline);
        assert!(s.conversation_stream_connected);
        assert!(can_send(&s));
    }

    #[test]
    fn unconfirmed_lock_persists_across_session_reopen_and_announces_uncertainty() {
        let (sender, receiver) = codenomad_client::bounded(2);
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        let mut first = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        first.workspace = "ws".into();
        first.session = "ses-1".into();
        let mut second = first.clone();
        second.session = "ses-2".into();
        let project = crate::catalog::Project {
            id: "ws".into(),
            path: "/tmp/ws".into(),
            temporary: false,
        };
        s.screen.launcher_mut().unwrap().project = Some(project.clone());
        workspace::opened(&mut s, &project);
        workspace::bound(&mut s, &first);
        s.phase = Phase::Ready;
        s.commands = Some(sender.clone());
        s.composer.picker.set_attachments_supported(true);
        s.composer.draft.attachments.push(Attachment::Device {
            name: "clip.png".into(),
            mime: "image/png".into(),
            bytes: std::sync::Arc::from(vec![7u8; 4096]),
            token: None,
        });
        s.draft = TextEdit::new("attempt");
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let id = prompt.id.unwrap();
        let row = rt.state.messages.pop().unwrap();
        acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
        assert!(rt.state.composer.announce_unconfirmed);
        assert!(rt.state.composer.restored);
        let mut seen = std::collections::HashSet::new();
        assert_eq!(
            rt.state.composer.add_unique_inline_usage(&mut seen, true),
            (1, 4096),
            "restored shared Arc attachment bytes must be counted once across draft and unconfirmed lock"
        );
        // Adding a second distinct device attachment counts both unique Arc allocations once.
        let mut with_extra = rt.state.composer.draft.clone();
        with_extra.attachments.push(Attachment::Device {
            name: "extra.png".into(),
            mime: "image/png".into(),
            bytes: std::sync::Arc::from(vec![9u8; 2048]),
            token: None,
        });
        let saved_draft = std::mem::replace(&mut rt.state.composer.draft, with_extra);
        let mut seen_with_extra = std::collections::HashSet::new();
        assert_eq!(
            rt.state
                .composer
                .add_unique_inline_usage(&mut seen_with_extra, true),
            (2, 4096 + 2048),
            "adding a new file to a restored draft must not double-count restored Arc bytes"
        );
        rt.state.composer.draft = saved_draft;
        workspace::capture(&mut rt.state);
        workspace::bound(&mut rt.state, &second);
        assert!(rt.state.composer.unconfirmed_id().is_none());
        let restored_draft = workspace::bound(&mut rt.state, &first);
        rt.state.draft = TextEdit::new(restored_draft);
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
        assert!(!can_send(&rt.state));
        // Reopening retains the unconfirmed lock and the saved native draft attachments.
        let tab_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        rt.update(|s, tx| workspace::close(s, &tab_key, tx));
        assert_ne!(
            rt.state.workspace.as_ref().unwrap().active_key(),
            tab_key.as_str(),
            "closing the active tab must replace it with a fresh tab"
        );
        workspace::opened(&mut rt.state, &project);
        let reopened_draft = workspace::bound(&mut rt.state, &first);
        rt.state.draft = TextEdit::new(reopened_draft);
        rt.state.composer.attachments_missing = false;
        rt.state.phase = Phase::Ready;
        rt.state.commands = Some(sender.clone());
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
        let mut reopened_seen = std::collections::HashSet::new();
        assert_eq!(
            rt.state
                .composer
                .add_unique_inline_usage(&mut reopened_seen, true),
            if cfg!(target_arch = "wasm32") {
                (0, 0)
            } else {
                (1, 4096)
            },
        );
        assert!(
            !rt.state.composer.attachments_missing,
            "reopen assertion must isolate the unconfirmed lock rather than missing attachments"
        );
        assert!(
            !can_send(&rt.state),
            "reopened session must remain blocked by the unconfirmed lock even with live commands"
        );
        // Anchor installation reconciles the unconfirmed send just like Sync and pagination.
        crate::chat::reader::install_anchor(
            &mut rt.state,
            crate::history::Page {
                rows: vec![row],
                older: None,
                newer: None,
                running: false,
                user_file_references: false,
            },
        );
        assert!(rt.state.composer.unconfirmed_id().is_none());
        assert!(
            rt.state.draft.text.is_empty(),
            "confirming a reopened unconfirmed attempt must clear its untouched restored draft"
        );
        workspace::bound(&mut rt.state, &second);
        let after_confirm = workspace::bound(&mut rt.state, &first);
        assert!(
            after_confirm.is_empty(),
            "confirmed draft must not resurrect after switching sessions"
        );
        assert!(rt.state.composer.unconfirmed_id().is_none());
    }

    #[test]
    fn unconfirmed_lock_blocks_sibling_tab_and_clears_globally_on_reconcile() {
        let (sender, receiver) = codenomad_client::bounded(2);
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        let mut first = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        first.workspace = "ws".into();
        first.session = "ses-1".into();
        let project = crate::catalog::Project {
            id: "ws".into(),
            path: "/tmp/ws".into(),
            temporary: false,
        };
        s.screen.launcher_mut().unwrap().project = Some(project.clone());
        workspace::opened(&mut s, &project);
        workspace::bound(&mut s, &first);
        s.phase = Phase::Ready;
        s.commands = Some(sender.clone());
        s.draft = TextEdit::new("tab A attempt");
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        let tab_a = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        // Open sibling Tab B on the exact same project and session.
        rt.update(|s, tx| workspace::new_tab(s, tx));
        let tab_b = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        workspace::opened(&mut rt.state, &project);
        workspace::bound(&mut rt.state, &first);
        rt.state.phase = Phase::Ready;
        rt.state.commands = Some(sender.clone());
        rt.state.draft = TextEdit::new("tab B draft");
        // Switch back to Tab A and send -> Unconfirmed.
        rt.update(|s, tx| workspace::select(s, &tab_a, tx));
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let id = prompt.id.unwrap();
        // Keep the optimistic row in Tab A: Unconfirmed must NOT self-confirm on its own local echo.
        let native_row = rt
            .state
            .messages
            .iter()
            .find(|row| row.id == id)
            .unwrap()
            .clone();
        acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
        assert_eq!(rt.state.draft.text, "tab A attempt");
        assert!(rt.state.composer.announce_unconfirmed);
        assert!(!can_send(&rt.state));
        // Origin Tab A browses Recall while holding the restored unconfirmed draft and an error flag.
        rt.state.composer.send_error = true;
        rt.update(|s, tx| {
            assert!(crate::composer::recall::step(s, true, true, tx));
        });
        assert!(rt.state.composer.recall.is_some());
        // Switching to already-open sibling Tab B must block sending while Tab A is still open.
        rt.update(|s, tx| workspace::select(s, &tab_b, tx));
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
        assert!(!can_send(&rt.state));
        // Native sync in sibling Tab B reconciles globally, clearing Tab A's Recall saved draft and error flags.
        crate::chat::reader::install_page(
            &mut rt.state,
            crate::history::Page {
                rows: vec![native_row],
                older: None,
                newer: None,
                running: false,
                user_file_references: false,
            },
            None,
        );
        assert!(rt.state.composer.unconfirmed_id().is_none());
        assert!(!rt.state.composer.announce_unconfirmed);
        assert_eq!(rt.state.draft.text, "tab B draft");
        // Returning to Tab A must show cleared lock, cleared errors, and cleared Recall saved draft.
        rt.update(|s, tx| workspace::select(s, &tab_a, tx));
        assert!(rt.state.composer.unconfirmed_id().is_none());
        assert!(!rt.state.composer.send_error);
        assert!(!rt.state.composer.announce_unconfirmed);
        crate::composer::recall::restore(&mut rt.state);
        assert!(rt.state.draft.text.is_empty());
        // Closing sibling Tab B afterwards must not reintroduce the reconciled lock.
        rt.update(|s, tx| workspace::close(s, &tab_b, tx));
        assert!(rt.state.composer.unconfirmed_id().is_none());
        assert!(!workspace::has_unconfirmed(&rt.state));
        rt.state.draft = TextEdit::new("next");
        assert!(can_send(&rt.state));
    }

    #[test]
    fn direct_mode_enforces_window_device_attachment_budget_with_prompt_history() {
        let mut s = crate::init();
        assert!(s.workspace.is_none());
        // Record 60 MiB of distinct inline device files in direct-mode prompt_history.
        for index in 0..12 {
            s.draft = TextEdit::new(format!("history-{index}"));
            s.composer.draft.attachments.clear();
            s.composer.draft.attachments.push(Attachment::Device {
                name: format!("h-{index}.bin"),
                mime: "application/octet-stream".into(),
                bytes: std::sync::Arc::from(vec![index as u8; 5 * 1024 * 1024]),
                token: None,
            });
            assert!(crate::composer::recall::record(
                &mut s,
                format!("history-{index}"),
                false
            ));
        }
        s.draft.clear();
        s.composer.draft.attachments.clear();
        // Adding a new 5 MiB distinct device file pushes total to 65 MiB (> 64 MiB budget).
        s.composer.draft.attachments.push(Attachment::Device {
            name: "over-limit.bin".into(),
            mime: "application/octet-stream".into(),
            bytes: std::sync::Arc::from(vec![99u8; 5 * 1024 * 1024]),
            token: None,
        });
        assert!(
            !workspace::attachment_draft_admissible(&s),
            "direct mode must enforce the 64 MiB window device attachment budget including prompt_history"
        );
    }

    #[test]
    fn recall_zero_byte_files_count_toward_window_device_file_limit() {
        let mut s = crate::init();
        assert!(s.workspace.is_none());
        let files_per_entry = 8usize;
        let entries = workspace::MAX_WINDOW_DEVICE_FILES / files_per_entry;
        assert_eq!(
            entries * files_per_entry,
            workspace::MAX_WINDOW_DEVICE_FILES
        );
        for index in 0..entries {
            s.draft = TextEdit::new(format!("zero-{index}"));
            s.composer.draft.attachments.clear();
            for file in 0..files_per_entry {
                s.composer.draft.attachments.push(Attachment::Device {
                    name: format!("empty-{index}-{file}.txt"),
                    mime: "text/plain".into(),
                    bytes: std::sync::Arc::from(Vec::<u8>::new()),
                    token: None,
                });
            }
            assert!(crate::composer::recall::record(
                &mut s,
                format!("zero-{index}"),
                false
            ));
        }
        s.draft.clear();
        s.composer.draft.attachments.clear();
        s.composer.draft.attachments.push(Attachment::Device {
            name: "over-file-limit.txt".into(),
            mime: "text/plain".into(),
            bytes: std::sync::Arc::from(Vec::<u8>::new()),
            token: None,
        });
        assert!(
            !workspace::attachment_draft_admissible(&s),
            "distinct zero-byte files in Recall must count toward MAX_WINDOW_DEVICE_FILES"
        );
    }

    #[test]
    fn oldest_is_blocked_while_stream_is_offline_in_detached_history() {
        let (sender, receiver) = codenomad_client::bounded(1);
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s.history_detached = true;
        s.stream_offline = true;
        s.can_older = true;
        s.commands = Some(sender);
        s.messages.push(
            Message {
                completed: true,
                id: "m1".into(),
                role: "user".into(),
                body: "hello".into(),
                usage: None,
                parts: vec![],
            }
            .into(),
        );
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            crate::chat::reader::oldest(s, tx);
        });
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn closed_tab_reconcile_matches_attachments_and_forgets_recall_bytes() {
        let (sender, receiver) = codenomad_client::bounded(2);
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        let mut first = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        first.workspace = "ws".into();
        first.session = "ses-1".into();
        let project = crate::catalog::Project {
            id: "ws".into(),
            path: "/tmp/ws".into(),
            temporary: false,
        };
        s.screen.launcher_mut().unwrap().project = Some(project.clone());
        workspace::opened(&mut s, &project);
        workspace::bound(&mut s, &first);
        s.phase = Phase::Ready;
        s.commands = Some(sender.clone());
        s.composer.picker.set_attachments_supported(true);
        // Send an attachment-only prompt (empty text + skill + device file) -> Unconfirmed.
        s.composer.draft.attachments.push(Attachment::Skill {
            id: "review".into(),
            name: "Review".into(),
        });
        s.composer.draft.attachments.push(Attachment::Device {
            name: "big.bin".into(),
            mime: "application/octet-stream".into(),
            bytes: std::sync::Arc::from(vec![3u8; 4 * 1024 * 1024]),
            token: None,
        });
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let id = prompt.id.unwrap();
        let row = rt.state.messages.pop().unwrap();
        acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
        // Closing the tab must release Recall's 4 MiB device bytes for that tab.
        let tab_key = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        rt.update(|s, tx| workspace::close(s, &tab_key, tx));
        let mut seen = std::collections::HashSet::new();
        assert_eq!(
            rt.state.prompt_history.unique_inline_usage(&mut seen),
            (0, 0),
            "closing a tab must drop Recall inline bytes belonging to that tab"
        );
        // Reopen the project and session: attachment-only draft is restored (with Skill kept),
        // and confirming the native message clears the restored Skill attachment too.
        workspace::opened(&mut rt.state, &project);
        let reopened_text = workspace::bound(&mut rt.state, &first);
        rt.state.draft = TextEdit::new(reopened_text);
        assert!(rt.state.draft.text.is_empty());
        assert_eq!(
            rt.state.composer.draft.attachments.len(),
            if cfg!(target_arch = "wasm32") { 1 } else { 2 }
        );
        assert_eq!(rt.state.composer.unconfirmed_id(), Some(id.as_str()));
        crate::chat::reader::install_page(
            &mut rt.state,
            crate::history::Page {
                rows: vec![row],
                older: None,
                newer: None,
                running: false,
                user_file_references: false,
            },
            None,
        );
        assert!(rt.state.composer.unconfirmed_id().is_none());
        assert!(
            rt.state.composer.draft.attachments.is_empty(),
            "confirming an attachment-only unconfirmed send must clear its restored attachments"
        );
        assert!(!rt.state.composer.attachments_missing);
    }

    #[test]
    fn closed_tab_reconcile_preserves_independent_draft_with_different_attachments() {
        let (sender, receiver) = codenomad_client::bounded(2);
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        let mut first = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        first.workspace = "ws".into();
        first.session = "ses-1".into();
        let project = crate::catalog::Project {
            id: "ws".into(),
            path: "/tmp/ws".into(),
            temporary: false,
        };
        s.screen.launcher_mut().unwrap().project = Some(project.clone());
        workspace::opened(&mut s, &project);
        workspace::bound(&mut s, &first);
        s.phase = Phase::Ready;
        s.commands = Some(sender.clone());
        s.composer.picker.set_attachments_supported(true);
        // Tab A has text "same" + Skill("alpha"), closes and enters ui.closed.
        s.draft = TextEdit::new("same");
        s.composer.draft.attachments.push(Attachment::Skill {
            id: "alpha".into(),
            name: "Alpha".into(),
        });
        let mut rt = Runtime::new(s, crate::view, (600.0, 600.0), Env::new(false, 1.0));
        let tab_a = rt.state.workspace.as_ref().unwrap().active_key().to_owned();
        rt.update(|s, tx| workspace::new_tab(s, tx));
        workspace::opened(&mut rt.state, &project);
        workspace::bound(&mut rt.state, &first);
        rt.state.phase = Phase::Ready;
        rt.state.commands = Some(sender.clone());
        rt.state.composer.picker.set_attachments_supported(true);
        // Close Tab A so its draft ("same" + Skill("alpha")) sits in ui.closed.
        rt.update(|s, tx| workspace::close(s, &tab_a, tx));
        // Tab B sends text "same" with NO attachments -> Unconfirmed, then confirmed.
        rt.state.draft = TextEdit::new("same");
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected prompt")
        };
        let id = prompt.id.unwrap();
        let row = rt.state.messages.pop().unwrap();
        acknowledge(&mut rt.state, &id, PromptOutcome::Unconfirmed);
        crate::chat::reader::install_page(
            &mut rt.state,
            crate::history::Page {
                rows: vec![row],
                older: None,
                newer: None,
                running: false,
                user_file_references: false,
            },
            None,
        );
        assert!(rt.state.composer.unconfirmed_id().is_none());
        // Reopening a fresh tab must still see Tab A's distinct draft ("same" + Skill("alpha")) intact.
        rt.update(|s, tx| workspace::new_tab(s, tx));
        workspace::opened(&mut rt.state, &project);
        let text = workspace::bound(&mut rt.state, &first);
        assert_eq!(text, "same");
        assert_eq!(rt.state.composer.draft.attachments.len(), 1);
    }

    #[test]
    fn b1_send_attaches_voice_and_worktree_session_instructions_to_prompt_slash_and_shell() {
        let mut s = crate::init();
        crate::gallery::shell::fixture(&mut s);
        let (sender, receiver) = codenomad_client::bounded(4);
        s.commands = Some(sender);
        s.phase = Phase::Ready;
        let backend = crate::backend::Backend {
            workspace: "ws_b1".into(),
            session: "ses_b1".into(),
            ..crate::backend::Backend::unauthenticated("http://127.0.0.1:1/").unwrap()
        };
        crate::git::connected(&mut s, &backend);
        crate::git::fixture_inventory(
            &mut s,
            codenomad_client::git::Worktrees {
                repository: codenomad_client::git::Repository::Git,
                default_directory: Some("/repo/.codenomad/worktrees".into()),
                non_removable: Default::default(),
                trees: vec![codenomad_client::git::Worktree {
                    slug: "root".into(),
                    label: None,
                    directory: "/repo".into(),
                    service_directory: None,
                    branch: Some("main".into()),
                    head: None,
                    missing: false,
                }],
            },
        );
        s.transcript_display.messages.speech.conversation_mode = true;
        s.draft = TextEdit::new("hello world");
        let mut rt = Runtime::new(s, crate::view, (800.0, 600.0), Env::new(false, 1.0));

        // 1. Regular prompt carries voice_mode = true and default worktree directory.
        rt.update(|s, tx| send(s, tx, false));
        let Command::Prompt(prompt) = receiver.try_recv().unwrap() else {
            panic!("expected Command::Prompt");
        };
        assert_eq!(
            prompt.instructions,
            Some(
                codenomad_client::session_instructions::SessionInstructions {
                    voice_mode: true,
                    default_worktree_directory: Some("/repo/.codenomad/worktrees".into()),
                }
            )
        );
        acknowledge(
            &mut rt.state,
            prompt.id.as_deref().unwrap(),
            PromptOutcome::Confirmed(prompt.id.clone().unwrap()),
        );

        // 2. Slash command carries updated voice_mode = false and worktree directory.
        rt.state
            .transcript_display
            .messages
            .speech
            .conversation_mode = false;
        rt.state.composer.picker.add_test_command("review");
        rt.state.draft = TextEdit::new("/review src");
        rt.update(|s, tx| send(s, tx, false));
        let Command::Slash {
            attempt,
            instructions,
            ..
        } = receiver.try_recv().unwrap()
        else {
            panic!("expected Command::Slash");
        };
        assert_eq!(
            instructions,
            Some(
                codenomad_client::session_instructions::SessionInstructions {
                    voice_mode: false,
                    default_worktree_directory: Some("/repo/.codenomad/worktrees".into()),
                }
            )
        );
        acknowledge(
            &mut rt.state,
            &attempt,
            PromptOutcome::Confirmed(attempt.clone()),
        );

        // 3. Shell command carries current voice_mode and worktree directory.
        rt.state
            .transcript_display
            .messages
            .speech
            .conversation_mode = true;
        rt.state.composer.shell_mode = true;
        rt.state.draft = TextEdit::new("git status");
        rt.update(|s, tx| send(s, tx, false));
        let Command::Shell { instructions, .. } = receiver.try_recv().unwrap() else {
            panic!("expected Command::Shell");
        };
        assert_eq!(
            instructions,
            Some(
                codenomad_client::session_instructions::SessionInstructions {
                    voice_mode: true,
                    default_worktree_directory: Some("/repo/.codenomad/worktrees".into()),
                }
            )
        );
    }
}
