//! Arrival guard, Question provenance boundary, and exact rendered-request identity for the
//! interruption dock.

use super::super::Ui;
use crate::agent_api::{Form, FormKind, FormOwner, Permission, PermissionReview, ToolSource};
use serde_json::Value;
use std::rc::Rc;

/// Newly shown or replaced Questions ignore submit keys (`Enter`, `Ctrl+Enter`/`Cmd+Enter`,
/// `Enter`/`Space` on `answer-question`, and single-question single-choice `1–9` auto-submit)
/// for 800 ms unless the user first interacts inside the dock.
const ARRIVAL_SUBMIT_GUARD_SECS: f64 = 0.8;

pub(in crate::agent) struct PermissionIdentity {
    pub(in crate::agent) id: String,
    target_session: String,
    message: String,
    supported: bool,
    can_save: bool,
    tool: Option<ToolSource>,
    review: PermissionReview,
}

impl PermissionIdentity {
    fn from_permission(permission: &Permission, active_session: &str) -> Self {
        Self {
            id: permission.id.clone(),
            target_session: permission.target_session(active_session).to_owned(),
            message: permission.message.clone(),
            supported: permission.supported,
            can_save: permission.can_save,
            tool: permission.tool.clone(),
            review: permission.review(),
        }
    }

    pub(in crate::agent) fn matches(&self, permission: &Permission, active_session: &str) -> bool {
        self.id == permission.id
            && self.target_session == permission.target_session(active_session)
            && self.message == permission.message
            && self.supported == permission.supported
            && self.can_save == permission.can_save
            && self.tool == permission.tool
            && self.review.action == permission.action
            && self.review.resources == permission.resources
            && self.review.save == permission.save
            && self.review.diff == permission.diff
            && self.review.detail == permission.detail
            && self.review.review_v2 == permission.review_v2
    }
}

pub(in crate::agent) struct FormIdentity {
    pub(in crate::agent) id: String,
    owner: FormOwner,
    kind: Option<FormKind>,
    infer_websearch: bool,
    tool: Option<ToolSource>,
    title: String,
    fields: Vec<Value>,
}

impl FormIdentity {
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

    pub(in crate::agent) fn matches(&self, form: &Form) -> bool {
        self.id == form.id
            && self.owner == form.owner
            && self.kind == form.kind
            && self.infer_websearch == form.infer_websearch
            && self.tool == form.tool
            && self.title == form.title
            && self.fields == form.fields
    }
}

enum RenderedRequest {
    None,
    Permission(Rc<PermissionIdentity>),
    Form(Rc<FormIdentity>),
}

impl Default for RenderedRequest {
    fn default() -> Self {
        Self::None
    }
}

#[derive(Default)]
pub(in crate::agent) struct QuestionKeyGuard {
    rendered: RenderedRequest,
    rendered_scope: Option<Rc<()>>,
    question_supported: bool,
    presented: bool,
    presentation_epoch: u64,
    shown_at: Option<f64>,
    interacted: bool,
}

impl QuestionKeyGuard {
    fn clear(&mut self) {
        self.rendered = RenderedRequest::None;
        self.rendered_scope = None;
        self.question_supported = false;
        self.presented = false;
        self.shown_at = None;
        self.interacted = false;
    }

    fn matches_scope(&self, scope: &Rc<()>) -> bool {
        self.rendered_scope
            .as_ref()
            .is_some_and(|cur| Rc::ptr_eq(cur, scope))
    }

    fn observe_permission(
        &mut self,
        permission: &Permission,
        active_session: &str,
    ) -> Rc<PermissionIdentity> {
        if let RenderedRequest::Permission(cur) = &self.rendered
            && cur.matches(permission, active_session)
        {
            return Rc::clone(cur);
        }
        let next = Rc::new(PermissionIdentity::from_permission(
            permission,
            active_session,
        ));
        self.rendered = RenderedRequest::Permission(Rc::clone(&next));
        self.rendered_scope = None;
        self.question_supported = false;
        self.presentation_epoch = self.presentation_epoch.wrapping_add(1);
        self.presented = false;
        self.shown_at = None;
        self.interacted = false;
        next
    }

    fn observe_form(&mut self, form: &Form, supported: bool) -> Rc<FormIdentity> {
        let question_supported = supported && is_question_form(form);
        if let RenderedRequest::Form(cur) = &self.rendered
            && cur.matches(form)
        {
            if self.question_supported != question_supported {
                self.question_supported = question_supported;
                self.rendered_scope = None;
                self.presentation_epoch = self.presentation_epoch.wrapping_add(1);
                self.presented = false;
                self.shown_at = None;
                self.interacted = false;
            }
            return Rc::clone(cur);
        }
        let next = Rc::new(FormIdentity::from_form(form));
        self.rendered = RenderedRequest::Form(Rc::clone(&next));
        self.rendered_scope = None;
        self.question_supported = question_supported;
        self.presentation_epoch = self.presentation_epoch.wrapping_add(1);
        self.presented = false;
        self.shown_at = None;
        self.interacted = false;
        next
    }

    fn bind_presentation_scope(&mut self, scope: &Rc<()>) -> Option<u64> {
        if matches!(self.rendered, RenderedRequest::None) {
            self.rendered_scope = None;
            return None;
        }
        match &self.rendered_scope {
            Some(cur) if Rc::ptr_eq(cur, scope) => {}
            None => {
                self.rendered_scope = Some(Rc::clone(scope));
            }
            Some(_) => {
                self.rendered_scope = Some(Rc::clone(scope));
                self.presentation_epoch = self.presentation_epoch.wrapping_add(1);
                self.presented = false;
                self.shown_at = None;
                self.interacted = false;
            }
        }
        Some(self.presentation_epoch)
    }

    fn stamp_clock(&mut self, scope: &Rc<()>, epoch: u64, now: f64) {
        if !matches!(self.rendered, RenderedRequest::None)
            && self.presentation_epoch == epoch
            && self.matches_scope(scope)
        {
            self.presented = true;
            if self.question_supported && self.shown_at.is_none() && now.is_finite() {
                self.shown_at = Some(now);
            }
        }
    }

    fn note_interacted_id(&mut self, form_id: &str) {
        if self.question_supported
            && self.presented
            && matches!(&self.rendered, RenderedRequest::Form(cur) if cur.id == form_id)
        {
            self.interacted = true;
        }
    }

    fn note_interacted_active(&mut self) {
        if self.question_supported && self.presented {
            self.interacted = true;
        }
    }

    fn matches_permission(&self, permission: &Permission, active_session: &str) -> bool {
        self.presented
            && matches!(
                &self.rendered,
                RenderedRequest::Permission(cur) if cur.matches(permission, active_session)
            )
    }

    fn matches_permission_rc(&self, expected: &Rc<PermissionIdentity>) -> bool {
        self.presented
            && matches!(&self.rendered, RenderedRequest::Permission(cur) if Rc::ptr_eq(cur, expected))
    }

    fn matches_form(&self, form: &Form) -> bool {
        self.presented && matches!(&self.rendered, RenderedRequest::Form(cur) if cur.matches(form))
    }

    fn matches_form_rc(&self, expected: &Rc<FormIdentity>) -> bool {
        self.presented
            && matches!(&self.rendered, RenderedRequest::Form(cur) if Rc::ptr_eq(cur, expected))
    }

    fn matches_rendered_question(&self, form: &Form) -> bool {
        self.question_supported && self.matches_form(form)
    }

    fn allow_submit_key(&mut self, form: &Form, now: f64) -> bool {
        if !self.matches_rendered_question(form) || !now.is_finite() {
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

    fn forget(&mut self, form: bool, id: &str) {
        let matches = if form {
            matches!(&self.rendered, RenderedRequest::Form(cur) if cur.id == id)
        } else {
            matches!(&self.rendered, RenderedRequest::Permission(cur) if cur.id == id)
        };
        if matches {
            self.clear();
        }
    }
}

/// Single provenance and choice-field safety boundary for Question keyboard shortcuts and custom
/// answers.
pub(in crate::agent) fn is_question_form(form: &Form) -> bool {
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
    pub(in crate::agent) fn observe_rendered_permission(
        &self,
        permission: &Permission,
    ) -> Rc<PermissionIdentity> {
        self.question_guard
            .borrow_mut()
            .observe_permission(permission, self.session_id())
    }

    pub(in crate::agent) fn observe_rendered_form(
        &self,
        form: &Form,
        supported: bool,
    ) -> Rc<FormIdentity> {
        self.question_guard
            .borrow_mut()
            .observe_form(form, supported)
    }

    pub(crate) fn clear_rendered_request(&self) {
        self.question_guard.borrow_mut().clear();
    }

    pub(in crate::agent) fn presentation_probe(&self, scope: &Rc<()>) -> Option<rune::El> {
        let epoch = self
            .question_guard
            .borrow_mut()
            .bind_presentation_scope(scope)?;
        let instance_id = self.instance_id;
        let mount_scope = Rc::clone(scope);
        Some(
            rune_theme_codenomad::layout::layout_probe(format!(
                "question-arrival-{instance_id}-{epoch}"
            ))
            .on_mount(move |s: &mut crate::State, tx| {
                tx.live_only();
                if s.current_scope(&mount_scope)
                    && let Some(a) = s.agent.as_ref()
                    && a.instance_id == instance_id
                {
                    a.question_guard
                        .borrow_mut()
                        .stamp_clock(&mount_scope, epoch, tx.clock());
                }
            }),
        )
    }

    pub(in crate::agent) fn note_question_interaction(&self, form_id: &str) {
        self.question_guard.borrow_mut().note_interacted_id(form_id);
    }

    pub(super) fn note_question_interaction_active(&self) {
        self.question_guard.borrow_mut().note_interacted_active();
    }

    pub(in crate::agent) fn rendered_permission_matches(&self, permission: &Permission) -> bool {
        self.question_guard
            .borrow()
            .matches_permission(permission, self.session_id())
    }

    pub(in crate::agent) fn matches_rendered_permission_identity(
        &self,
        expected: &Rc<PermissionIdentity>,
    ) -> bool {
        !self.dock_collapsed
            && self.selected == expected.id
            && self.question_guard.borrow().matches_permission_rc(expected)
            && self
                .permissions
                .iter()
                .find(|p| p.id == expected.id)
                .is_some_and(|p| expected.matches(p, self.session_id()))
    }

    pub(in crate::agent) fn rendered_form_matches(&self, form: &Form) -> bool {
        self.question_guard.borrow().matches_form(form)
    }

    pub(in crate::agent) fn matches_rendered_form_identity(
        &self,
        expected: &Rc<FormIdentity>,
    ) -> bool {
        !self.dock_collapsed
            && self.selected == expected.id
            && !self.permissions.iter().any(|p| p.id == expected.id)
            && self.question_guard.borrow().matches_form_rc(expected)
            && self
                .forms
                .iter()
                .find(|f| f.id == expected.id)
                .is_some_and(|f| expected.matches(f))
    }

    pub(super) fn rendered_question_matches(&self, form: &Form) -> bool {
        self.question_guard.borrow().matches_rendered_question(form)
    }

    pub(super) fn allow_question_submit_key(&self, form: &Form, now: f64) -> bool {
        self.question_guard.borrow_mut().allow_submit_key(form, now)
    }

    pub(in crate::agent) fn forget_rendered_request(&self, form: bool, id: &str) {
        self.question_guard.borrow_mut().forget(form, id);
    }

    #[cfg(test)]
    pub(in crate::agent) fn has_rendered_request(&self) -> bool {
        !matches!(self.question_guard.borrow().rendered, RenderedRequest::None)
    }
}
