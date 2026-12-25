use super::PendingSend;
use crate::composer::{
    draft::{Attachment, Draft},
    draft_storage::SavedParts,
    long_paste,
};
use rune::edit::TextEdit;
use std::{
    collections::BTreeSet,
    hash::{DefaultHasher, Hash, Hasher},
};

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
    pub(super) fn from_send(send: &PendingSend) -> Self {
        let (text_len, text_hash) = hash_text(&send.edit.text);
        let (attachments_len, attachments_hash) =
            hash_attachments(&send.edit, &send.draft.attachments);
        let saved_parts = SavedParts::capture(&send.draft, false, &send.edit);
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
            optimistic_running: None,
            refocus: false,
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
        let draft = Draft::default();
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
            && SavedParts::capture(draft, true, edit).map(|parts| parts.fingerprint())
                == self.missing_device_fingerprint
            && (missing || self.missing_device_fingerprint.is_some())
    }
    pub(crate) fn matches_saved(
        &self,
        text: Option<&str>,
        parts: Option<&SavedParts>,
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
        parts.map(SavedParts::fingerprint) == self.saved_parts_fingerprint
    }
}
fn hash_text(text: &str) -> (usize, u64) {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    (text.len(), hasher.finish())
}
fn hash_attachments(edit: &TextEdit, attachments: &[Attachment]) -> (usize, u64) {
    let pasted: BTreeSet<_> = long_paste::active_tokens(edit).map(|(_, id)| id).collect();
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
