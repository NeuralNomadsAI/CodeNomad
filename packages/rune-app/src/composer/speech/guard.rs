use std::rc::{Rc, Weak};

use crate::State;

pub(super) struct DraftSnapshot {
    draft_epoch: u64,
    text: String,
    range: (usize, usize),
    attachments: Vec<super::super::draft::Attachment>,
    literal_spans: Vec<std::ops::Range<usize>>,
    attachments_missing: bool,
}

impl DraftSnapshot {
    pub(super) fn capture(s: &mut State) -> Self {
        let draft_epoch = s.composer.sync_draft_epoch(&s.draft);
        Self {
            draft_epoch,
            text: s.draft.text.clone(),
            range: s.draft.range(),
            attachments: s.composer.draft.attachments.clone(),
            literal_spans: super::super::literal::ranges(&s.draft).collect(),
            attachments_missing: s.composer.attachments_missing,
        }
    }

    pub(super) fn matches(&self, s: &State, draft_epoch: u64) -> bool {
        self.draft_epoch == draft_epoch
            && self.range == s.draft.range()
            && self.text == s.draft.text
            && self.attachments_missing == s.composer.attachments_missing
            && self.attachments == s.composer.draft.attachments
            && super::super::literal::ranges(&s.draft).eq(self.literal_spans.iter().cloned())
    }
}

#[derive(Clone)]
pub(super) struct DictationScope {
    input_scope: Weak<()>,
    binding_scope: Weak<()>,
    session_key: Option<(String, String)>,
}

impl DictationScope {
    pub(super) fn capture(s: &State) -> Self {
        Self {
            input_scope: Rc::downgrade(&s.input_scope),
            binding_scope: Rc::downgrade(&s.composer.picker.binding_scope()),
            session_key: s
                .composer
                .picker
                .backend()
                .map(|b| (b.workspace.clone(), b.session.clone())),
        }
    }

    pub(super) fn matches(&self, current: &Self) -> bool {
        self.input_scope.ptr_eq(&current.input_scope)
            && self.binding_scope.ptr_eq(&current.binding_scope)
            && self.session_key == current.session_key
    }
}
