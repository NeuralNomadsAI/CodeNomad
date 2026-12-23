//! Where a form is shown: the drafts its controls edit and the keys of its elements.
use crate::{State, agent_forms::Draft, screen::Editor};
use std::borrow::Cow;

type FieldId = (String, String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FormHost {
    /// The request dock of a conversation.
    Dock,
    /// A question card of a Direct thread.
    Direct,
}

impl FormHost {
    /// Element key of a field. The dock and Direct can show the same form at once.
    pub(super) fn key<'k>(self, form: &str, field: &'k str) -> Cow<'k, str> {
        match self {
            Self::Dock => Cow::Borrowed(field),
            Self::Direct => Cow::Owned(format!("direct:{form}:{field}")),
        }
    }

    pub(super) fn text_editor(self, id: FieldId) -> Editor {
        match self {
            Self::Dock => Editor::Form(id),
            Self::Direct => Editor::DirectForm(id),
        }
    }

    pub(super) fn custom_editor(self, id: FieldId) -> Editor {
        match self {
            Self::Dock => Editor::Custom(id),
            Self::Direct => Editor::DirectCustom(id),
        }
    }

    pub(super) fn editable(self, s: &State, form: &str) -> bool {
        match self {
            Self::Dock => s.agent.as_ref().is_some_and(|a| !a.forms_mutating()),
            Self::Direct => !s.shell.direct.forms.is_sending(form),
        }
    }

    pub(super) fn draft_mut<'s>(self, s: &'s mut State, id: &FieldId) -> Option<&'s mut Draft> {
        match self {
            Self::Dock => s.agent.as_mut().and_then(|a| a.drafts.get_mut(id)),
            Self::Direct => s.shell.direct.forms.draft_mut(id),
        }
    }

    /// The draft of a field, unless its form is being sent.
    pub(super) fn editable_draft_mut<'s>(
        self,
        s: &'s mut State,
        id: &FieldId,
    ) -> Option<&'s mut Draft> {
        self.editable(s, &id.0)
            .then(|| self.draft_mut(s, id))
            .flatten()
    }

    pub(super) fn choose(self, s: &mut State, id: &FieldId, value: &str) {
        match self {
            Self::Dock => {
                if let Some(a) = s.agent.as_mut() {
                    a.choose_form_option(&id.0, &id.1, value);
                }
            }
            Self::Direct => {
                if let Some(draft) = self.editable_draft_mut(s, id) {
                    draft.choose_option(value);
                }
            }
        }
    }

    pub(super) fn toggle(self, s: &mut State, id: &FieldId, value: &str, preserved: bool) {
        match self {
            Self::Dock => {
                if let Some(a) = s.agent.as_mut() {
                    a.toggle_multiselect_option(&id.0, &id.1, value, preserved);
                }
            }
            Self::Direct => s.shell.direct.forms.toggle(id, value, preserved),
        }
    }

    /// Lifts the dock's guard against keys typed before a new question was noticed.
    pub(super) fn note_interaction(self, s: &mut State, form: &str) {
        if self == Self::Dock
            && let Some(a) = s.agent.as_mut()
        {
            a.note_question_interaction(form);
        }
    }
}
