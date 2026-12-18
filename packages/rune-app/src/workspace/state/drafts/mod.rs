mod budget;
mod capture;
mod closed;
mod deletion;
mod delivery;
mod probes;
mod receipts;
mod recovery;
#[cfg(test)]
mod tests;

pub use budget::{
    attachment_draft_admissible, pasted_draft_admissible, window_inline_usage_without_history,
};
#[cfg(test)]
pub use capture::prompt_post_pending;
pub(crate) use capture::sync_no_session_draft;
#[cfg(test)]
pub(super) use capture::unconfirmed_drafts_full;
pub(super) use capture::{
    OutgoingPrompt, capture_draft, poll_outgoing_prompts, settle_outgoing_prompt,
};
pub use capture::{capture, draft_changed, release_prompt, settle_unconfirmed_pending};
#[cfg(test)]
pub(super) use closed::peek_closed_state_for_scope;
pub(super) use closed::{
    ClosedBundle, collect_closed_bundles_for_recovery, collect_open_clear_authorities,
    collect_open_clear_authorities_for,
};
#[cfg(test)]
pub use deletion::adopt_recovered_draft;
pub use deletion::session_deleted_hook;
pub(super) use deletion::{
    drain_window_deleted_sessions, drain_window_deleted_sessions_closing_with_uuid,
    poll_pending_deleted,
};
#[cfg(any(test, target_arch = "wasm32", feature = "test-support"))]
pub use delivery::bound;
#[cfg(test)]
pub use delivery::bound_with_adopt;
pub use delivery::bound_with_adopt_and_checkout;
pub(super) use delivery::sync_pending_closed_projections;
pub(super) use probes::{
    RestoredProbeOutcome, RestoredProbeResult, RestoredProbeTarget,
    note_sessions_present_in_scope_epochs, poll_restored_draft_checks,
};
pub use probes::{
    check_restored_draft_sessions, note_restored_draft_sessions_present,
    resume_restored_draft_checks,
};
pub use receipts::{
    confirm_unconfirmed, finish_saved_command, note_unconfirmed, reconcile_saved_shells,
};
pub(super) use receipts::{
    confirm_unconfirmed_for, finish_saved_command_for, note_unconfirmed_for,
};
#[cfg(test)]
pub use receipts::{
    has_unconfirmed, matches_saved_command, pending_prompt_ids, prompt_receipts_full,
};
pub use recovery::{note_session_deleted, recover_missing_session_draft};
pub(super) use recovery::{
    recover_missing_session_draft_closing_with_uuid, recover_missing_session_draft_in,
};

use super::Ui;
use crate::composer::{draft::Draft, draft_storage::SavedParts};

pub const MAX_WINDOW_DEVICE_FILES: usize = crate::composer::draft_storage::MAX_DEVICE_FILES;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct DraftCopy {
    text: Option<String>,
    attachment_draft: bool,
    attachment_parts: Option<SavedParts>,
}

impl DraftCopy {
    pub(super) fn from_parts(
        text: Option<String>,
        attachment_draft: bool,
        attachment_parts: Option<SavedParts>,
    ) -> Option<Self> {
        let text = text.filter(|text| !text.is_empty());
        let attachment_draft = attachment_draft || attachment_parts.is_some();
        let mut attachment_parts =
            attachment_parts.or_else(|| attachment_draft.then(SavedParts::missing));
        if let Some(parts) = &mut attachment_parts {
            parts.set_blob_bytes(|_| None);
        }
        (text.is_some() || attachment_draft || attachment_parts.is_some()).then_some(Self {
            text,
            attachment_draft,
            attachment_parts,
        })
    }

    pub(super) fn from_workspace(saved: &crate::workspace::Workspace, key: &str) -> Option<Self> {
        Self::from_parts(
            saved.drafts.get(key).cloned(),
            saved.attachment_drafts.contains(key),
            saved.attachment_parts.get(key).cloned(),
        )
    }
}

pub(super) fn saved_draft_fingerprint(saved: &super::Workspace, session: &str) -> String {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    saved.drafts.get(session).hash(&mut hasher);
    saved.attachment_parts.get(session).hash(&mut hasher);
    saved.attachment_drafts.contains(session).hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ClearAuthority {
    /// Hydrated from an explicit persisted `""` tombstone in a v1 snapshot.
    Persisted,
    /// Cleared/sent a specific restored or closed-delivered copy; targets only matching copies.
    Copy(DraftCopy),
    /// Cleared an independent local draft that was not derived from any restored/closed copy;
    /// suppresses older closed entries on reopen without targeting sibling restored copies.
    LocalOnly,
}

impl ClearAuthority {
    pub(super) fn matches_restored(&self, restored: Option<&DraftCopy>) -> bool {
        let Some(restored) = restored else {
            return false;
        };
        match self {
            Self::Persisted => true,
            Self::Copy(origin) => origin == restored,
            Self::LocalOnly => false,
        }
    }
}

pub(super) struct RecoveryOutcome {
    pub(super) recovered: bool,
    pub(super) deferred: bool,
}

#[derive(Default)]
pub(super) struct LiveDraft {
    text: Option<String>,
    parts: Option<(Draft, bool)>,
    unconfirmed: Option<crate::composer::UnconfirmedPrompt>,
    restored_command: Option<(crate::composer::UnconfirmedPrompt, bool)>,
}

impl LiveDraft {
    pub(super) fn unconfirmed_id(&self) -> Option<&str> {
        self.unconfirmed
            .as_ref()
            .map(crate::composer::UnconfirmedPrompt::id)
    }

    pub(super) fn unconfirmed_state(&self) -> Option<&crate::composer::UnconfirmedPrompt> {
        self.unconfirmed.as_ref()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.text.is_none()
            && self.parts.is_none()
            && self.unconfirmed.is_none()
            && self.restored_command.is_none()
    }

    fn clear_confirmed_command(&mut self, id: &str) -> bool {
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
        let Some(text) = &self.text else { return false };
        let Some((draft, missing)) = self.parts.as_mut() else {
            return false;
        };
        let mut edit = rune::edit::TextEdit::new(text);
        crate::composer::literal::restore(&mut edit, &draft.literal_spans);
        if !restore.matches_live(&edit, draft, *missing) {
            return false;
        }
        self.text = None;
        draft
            .attachments
            .retain(|part| !matches!(part, crate::composer::draft::Attachment::Pasted { .. }));
        draft.literal_spans.clear();
        true
    }

    pub(super) fn clear_unconfirmed_matching(
        &mut self,
        attempt_id: &str,
        saved_text: Option<&str>,
        saved_parts: Option<&SavedParts>,
        saved_has_attachment_draft: bool,
    ) -> bool {
        if self.unconfirmed_id() != Some(attempt_id) {
            return false;
        }
        let Some(send) = self.unconfirmed.take() else {
            return false;
        };
        let matches = if let Some((draft, missing)) = self.parts.as_ref() {
            let mut edit =
                rune::edit::TextEdit::new(self.text.as_deref().or(saved_text).unwrap_or(""));
            crate::composer::literal::restore(&mut edit, &draft.literal_spans);
            send.matches_live(&edit, draft, *missing || saved_has_attachment_draft)
        } else {
            send.matches_saved(
                self.text.as_deref().or(saved_text),
                saved_parts,
                saved_has_attachment_draft,
            )
        };
        if matches {
            self.text = None;
            self.parts = None;
            return true;
        }
        false
    }
}

impl LiveDraft {
    pub(super) fn has_content(&self) -> bool {
        self.text.as_deref().is_some_and(|t| !t.trim().is_empty())
            || self
                .parts
                .as_ref()
                .is_some_and(|(draft, _)| !draft.attachments.is_empty())
            || self.unconfirmed.is_some()
    }

    #[cfg(test)]
    pub(super) fn fixture_oversized(text: String) -> Self {
        Self {
            text: Some(text),
            ..Self::default()
        }
    }

    #[cfg(test)]
    pub(super) fn fixture_device_attachment(name: &str, bytes: &[u8]) -> Self {
        let mut draft = Draft::default();
        let _ = draft.attach(crate::composer::draft::Attachment::Device {
            name: name.into(),
            mime: "application/octet-stream".into(),
            bytes: std::sync::Arc::from(bytes),
            token: None,
        });
        Self {
            parts: Some((draft, false)),
            ..Self::default()
        }
    }

    pub(super) fn retained_bytes(&self, seen: &mut std::collections::HashSet<usize>) -> usize {
        self.text.as_ref().map_or(0, String::len).saturating_add(
            self.parts
                .as_ref()
                .map_or(0, |(draft, _)| draft.retained_bytes(seen)),
        )
    }
}

impl Ui {
    pub(crate) fn has_unsaved_large_drafts(&self) -> bool {
        self.entries
            .iter()
            .any(super::Entry::has_unsaved_large_drafts)
    }
}

impl super::Entry {
    pub(super) fn has_unsaved_large_drafts(&self) -> bool {
        self.live_drafts.values().any(|draft| draft.text.is_some())
    }

    pub(super) fn has_in_memory_only_drafts(&self) -> bool {
        self.live_drafts.values().any(|draft| {
            draft.text.is_some()
                || draft
                    .parts
                    .as_ref()
                    .is_some_and(|(d, _)| d.inline_usage().0 != 0)
                || draft.unconfirmed.is_some()
        })
    }
}
