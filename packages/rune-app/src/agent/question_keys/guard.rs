//! Arrival guard, Question provenance boundary, and exact rendered-request identity for the
//! interruption dock.

use super::super::Ui;
use crate::agent_api::{Form, FormKind, FormOwner, ToolSource};
use serde_json::Value;

/// Newly shown or replaced Questions ignore submit keys (`Enter`, `Ctrl+Enter`/`Cmd+Enter`,
/// `Enter`/`Space` on `answer-question`, and single-question single-choice `1–9` auto-submit)
/// for 800 ms unless the user first interacts inside the dock.
const ARRIVAL_SUBMIT_GUARD_SECS: f64 = 0.8;

struct QuestionIdentity {
    id: String,
    owner: FormOwner,
    kind: Option<FormKind>,
    infer_websearch: bool,
    tool: Option<ToolSource>,
    title: String,
    fields: Vec<Value>,
}

impl QuestionIdentity {
    fn from_form(form: &Form) -> Self {
        Self {
            id: form.id.clone(),
            owner: form.owner.clone(),
            kind: form.kind,
            infer_websearch: form.infer_websearch,
            tool: form.tool.clone(),
            title: form.title.clone(),
            fields: form.fields.clone(),
        }
    }

    fn matches(&self, form: &Form) -> bool {
        self.id == form.id
            && self.owner == form.owner
            && self.kind == form.kind
            && self.infer_websearch == form.infer_websearch
            && self.tool == form.tool
            && self.title == form.title
            && self.fields == form.fields
    }
}

#[derive(Default)]
pub(in crate::agent) struct QuestionKeyGuard {
    active: Option<QuestionIdentity>,
    shown_at: Option<f64>,
    interacted: bool,
}

impl QuestionKeyGuard {
    fn clear(&mut self) {
        self.active = None;
        self.shown_at = None;
        self.interacted = false;
    }

    fn observe_rendered(&mut self, form: Option<&Form>, supported: bool) {
        let Some(form) = form.filter(|f| supported && is_question_form(f)) else {
            self.clear();
            return;
        };
        if self.active.as_ref().is_some_and(|cur| cur.matches(form)) {
            return;
        }
        self.active = Some(QuestionIdentity::from_form(form));
        self.shown_at = None;
        self.interacted = false;
    }

    fn stamp_clock(&mut self, now: f64) {
        if self.active.is_some() && self.shown_at.is_none() && now.is_finite() {
            self.shown_at = Some(now);
        }
    }

    fn note_interacted_id(&mut self, form_id: &str) {
        if self.active.as_ref().is_some_and(|cur| cur.id == form_id) {
            self.interacted = true;
        }
    }

    fn note_interacted_active(&mut self) {
        if self.active.is_some() {
            self.interacted = true;
        }
    }

    fn has_rendered(&self) -> bool {
        self.active.is_some()
    }

    fn matches_rendered(&self, form: &Form) -> bool {
        self.active.as_ref().is_some_and(|cur| cur.matches(form))
    }

    fn allow_submit_key(&mut self, form: &Form, now: f64) -> bool {
        if !self.matches_rendered(form) || !now.is_finite() {
            return false;
        }
        if self.interacted {
            return true;
        }
        match self.shown_at {
            Some(start) if now >= start + ARRIVAL_SUBMIT_GUARD_SECS => {
                self.interacted = true;
                true
            }
            Some(_) => false,
            None => {
                self.shown_at = Some(now);
                false
            }
        }
    }

    fn forget(&mut self, form_id: &str) {
        if self.active.as_ref().is_some_and(|cur| cur.id == form_id) {
            self.clear();
        }
    }
}

/// Single provenance and choice-field safety boundary for Question keyboard shortcuts.
pub(super) fn is_question_form(form: &Form) -> bool {
    if !form.is_question()
        || form.infer_websearch
        || matches!(form.owner, FormOwner::Global(_))
        || form.fields.is_empty()
    {
        return false;
    }
    form.fields.iter().all(|field| {
        field["key"].as_str().is_some_and(|key| !key.is_empty())
            && matches!(field["type"].as_str(), Some("string" | "multiselect"))
            && field["options"].is_array()
            && field["hidden"] != true
            && field["when"].is_null()
    })
}

impl Ui {
    pub(in crate::agent) fn observe_rendered_question(&self, form: Option<&Form>, supported: bool) {
        self.question_guard
            .borrow_mut()
            .observe_rendered(form, supported);
    }

    pub(in crate::agent) fn clear_rendered_question(&self) {
        self.question_guard.borrow_mut().clear();
    }

    pub(in crate::agent) fn stamp_question_arrival(&self, now: f64) {
        self.question_guard.borrow_mut().stamp_clock(now);
    }

    pub(in crate::agent) fn note_question_interaction(&self, form_id: &str) {
        self.question_guard.borrow_mut().note_interacted_id(form_id);
    }

    pub(super) fn note_question_interaction_active(&self) {
        self.question_guard.borrow_mut().note_interacted_active();
    }

    pub(super) fn has_rendered_question(&self) -> bool {
        self.question_guard.borrow().has_rendered()
    }

    pub(super) fn rendered_question_matches(&self, form: &Form) -> bool {
        self.question_guard.borrow().matches_rendered(form)
    }

    pub(super) fn allow_question_submit_key(&self, form: &Form, now: f64) -> bool {
        self.question_guard.borrow_mut().allow_submit_key(form, now)
    }

    pub(in crate::agent) fn forget_question_guard(&self, form_id: &str) {
        self.question_guard.borrow_mut().forget(form_id);
    }
}
