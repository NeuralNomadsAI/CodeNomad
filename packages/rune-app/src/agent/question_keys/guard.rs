//! Arrival guard, Question classification, and rendered-request fingerprinting for the
//! interruption dock.

use super::super::Ui;
use crate::{
    agent_api::{Form, FormOwner},
    agent_forms::{self, Drafts},
};

/// Newly shown or replaced Questions ignore submit keys (`Enter`, `Ctrl+Enter`/`Cmd+Enter`,
/// and single-question single-choice `1–9` auto-submit) for 800 ms unless the user first
/// interacts inside the dock.
pub(super) const ARRIVAL_SUBMIT_GUARD_SECS: f64 = 0.8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RenderedQuestion {
    pub(super) id: String,
    pub(super) fingerprint: u64,
}

#[derive(Clone, Debug, Default, PartialEq)]
enum ArrivalGuard {
    #[default]
    Idle,
    PendingClock {
        key: RenderedQuestion,
    },
    Guarding {
        key: RenderedQuestion,
        until: f64,
    },
    Ready {
        key: RenderedQuestion,
    },
}

impl ArrivalGuard {
    fn key(&self) -> Option<&RenderedQuestion> {
        match self {
            Self::Idle => None,
            Self::PendingClock { key } | Self::Guarding { key, .. } | Self::Ready { key } => {
                Some(key)
            }
        }
    }
}

#[derive(Default)]
pub(in crate::agent) struct QuestionKeyGuard {
    rendered: Option<RenderedQuestion>,
    arrival: ArrivalGuard,
}

impl QuestionKeyGuard {
    fn observe_rendered(&mut self, next: Option<RenderedQuestion>) {
        match next {
            None => {
                self.rendered = None;
                self.arrival = ArrivalGuard::Idle;
            }
            Some(key) => {
                if self.arrival.key() != Some(&key) {
                    self.arrival = ArrivalGuard::PendingClock { key: key.clone() };
                }
                self.rendered = Some(key);
            }
        }
    }

    fn stamp_clock(&mut self, now: f64) {
        if !now.is_finite() {
            return;
        }
        match &self.arrival {
            ArrivalGuard::PendingClock { key } => {
                self.arrival = ArrivalGuard::Guarding {
                    key: key.clone(),
                    until: now + ARRIVAL_SUBMIT_GUARD_SECS,
                };
            }
            ArrivalGuard::Guarding { key, until } if now >= *until => {
                self.arrival = ArrivalGuard::Ready { key: key.clone() };
            }
            _ => {}
        }
    }

    fn note_interacted_id(&mut self, form_id: &str) {
        if let Some(rendered) = self.rendered.as_ref().filter(|r| r.id == form_id).cloned() {
            self.arrival = ArrivalGuard::Ready { key: rendered };
        }
    }

    fn note_interacted_rendered(&mut self) {
        if let Some(rendered) = self.rendered.clone() {
            self.arrival = ArrivalGuard::Ready { key: rendered };
        }
    }

    fn matches_rendered(&self, key: &RenderedQuestion) -> bool {
        self.rendered.as_ref() == Some(key)
    }

    fn allow_submit_key(&mut self, key: &RenderedQuestion, now: f64) -> bool {
        if !self.matches_rendered(key) || !now.is_finite() {
            return false;
        }
        match &self.arrival {
            ArrivalGuard::Ready { key: cur } if cur == key => true,
            ArrivalGuard::Guarding { key: cur, until } if cur == key && now >= *until => {
                self.arrival = ArrivalGuard::Ready { key: key.clone() };
                true
            }
            ArrivalGuard::Guarding { key: cur, until } if cur == key && now < *until => false,
            _ => {
                self.arrival = ArrivalGuard::Guarding {
                    key: key.clone(),
                    until: now + ARRIVAL_SUBMIT_GUARD_SECS,
                };
                false
            }
        }
    }

    fn forget(&mut self, form_id: &str) {
        if self.rendered.as_ref().is_some_and(|r| r.id == form_id) {
            self.rendered = None;
        }
        if self.arrival.key().is_some_and(|k| k.id == form_id) {
            self.arrival = ArrivalGuard::Idle;
        }
    }
}

/// Identifies OpenCode's native `question` tool Form strictly from fields available on
/// `agent_api::Form` (which preserves `infer_websearch` and `tool`, not raw `metadata.kind`).
///
/// Excludes Web Search / provider Forms, global/project Forms (MCP elicitations), non-tool
/// Forms, external/hidden/conditional Forms, and non-question field types.
pub(super) fn is_question_form(form: &Form) -> bool {
    if form.infer_websearch
        || matches!(form.owner, FormOwner::Global(_))
        || form.tool.is_none()
        || form.title != "Questions"
        || form.fields.is_empty()
    {
        return false;
    }
    form.fields.iter().enumerate().all(|(index, field)| {
        field["key"]
            .as_str()
            .is_some_and(|key| key == format!("q{index}"))
            && matches!(field["type"].as_str(), Some("string" | "multiselect"))
            && field["options"].is_array()
            && field["custom"] == true
            && field["hidden"] != true
            && field["when"].is_null()
    })
}

fn fnv_write(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash ^= u64::from(b);
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    *hash ^= 0xff;
    *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
}

fn question_fingerprint(form: &Form) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    fnv_write(&mut hash, form.id.as_bytes());
    match &form.owner {
        FormOwner::Session => fnv_write(&mut hash, b"session"),
        FormOwner::OtherSession(sid) => {
            fnv_write(&mut hash, b"other");
            fnv_write(&mut hash, sid.as_bytes());
        }
        FormOwner::Global(_) => fnv_write(&mut hash, b"global"),
    }
    fnv_write(&mut hash, form.title.as_bytes());
    fnv_write(&mut hash, &(form.fields.len() as u64).to_le_bytes());
    for field in &form.fields {
        fnv_write(
            &mut hash,
            field["key"].as_str().unwrap_or_default().as_bytes(),
        );
        fnv_write(
            &mut hash,
            field["type"].as_str().unwrap_or_default().as_bytes(),
        );
        fnv_write(
            &mut hash,
            &[
                u8::from(field["required"] == true),
                u8::from(field["custom"] == true),
                u8::from(field["hidden"] == true),
            ],
        );
        let options = agent_forms::normalized_options(field);
        fnv_write(&mut hash, &(options.len() as u64).to_le_bytes());
        for option in options {
            fnv_write(&mut hash, option.value.as_bytes());
            fnv_write(&mut hash, option.label.unwrap_or_default().as_bytes());
            fnv_write(&mut hash, option.description.unwrap_or_default().as_bytes());
        }
    }
    hash
}

pub(super) fn rendered_question(form: &Form, drafts: &Drafts) -> Option<RenderedQuestion> {
    if !is_question_form(form) {
        return None;
    }
    let eval = agent_forms::evaluate_form(form, drafts);
    if !eval.supported || eval.has_unanswerable_active || eval.has_invalid_hidden_active {
        return None;
    }
    Some(RenderedQuestion {
        id: form.id.clone(),
        fingerprint: question_fingerprint(form),
    })
}

impl Ui {
    pub(in crate::agent) fn observe_rendered_question(&self, form: Option<&Form>) {
        let next = form.and_then(|f| rendered_question(f, &self.drafts));
        self.question_guard.borrow_mut().observe_rendered(next);
    }

    pub(in crate::agent) fn clear_rendered_question(&self) {
        self.question_guard.borrow_mut().observe_rendered(None);
    }

    pub(in crate::agent) fn stamp_question_arrival(&self, now: f64) {
        self.question_guard.borrow_mut().stamp_clock(now);
    }

    pub(in crate::agent) fn note_question_interaction(&self, form_id: &str) {
        self.question_guard.borrow_mut().note_interacted_id(form_id);
    }

    pub(super) fn note_question_interaction_rendered(&self) {
        self.question_guard.borrow_mut().note_interacted_rendered();
    }

    pub(super) fn rendered_question_matches(&self, key: &RenderedQuestion) -> bool {
        self.question_guard.borrow().matches_rendered(key)
    }

    pub(super) fn allow_question_submit_key(&self, key: &RenderedQuestion, now: f64) -> bool {
        self.question_guard.borrow_mut().allow_submit_key(key, now)
    }

    pub(in crate::agent) fn forget_question_guard(&self, form_id: &str) {
        self.question_guard.borrow_mut().forget(form_id);
    }
}
