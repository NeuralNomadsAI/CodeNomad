//! Question forms answered inside a Direct thread.
use super::View;
use crate::{
    State,
    agent_api::{Form, FormKind, FormOwner},
    agent_form_view,
    agent_forms::{self, Draft, Drafts},
    platform, screen,
    strings::t,
};
use codenomad_client::{
    Receiver, TryRecvError,
    backend::Backend,
    bounded,
    direct::{self, DirectThread, Error, FormCard, FormStatus},
};
use rune::{El, Tx};
use rune_theme_codenomad::{form_controls, layout, shell::direct as theme};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

struct Sending {
    thread: String,
    rx: Receiver<Result<DirectThread, Error>>,
}

#[derive(Default)]
pub(crate) struct Forms {
    pending: Vec<Form>,
    drafts: Drafts,
    sending: HashMap<String, Sending>,
    failed: HashSet<String>,
    #[cfg(test)]
    pub(super) test_requests: Vec<(String, String, Option<Value>)>,
}

impl Forms {
    /// Opens the cards still waiting for an answer and drops those settled anywhere.
    pub(super) fn sync(&mut self, thread: &DirectThread) {
        for card in thread.messages.iter().filter_map(|m| m.form.as_ref()) {
            let known = self.pending.iter().position(|form| form.id == card.id);
            match (card.status, known) {
                (FormStatus::Pending, None) => self.pending.push(form(card)),
                (FormStatus::Answered | FormStatus::Cancelled, Some(index)) => {
                    self.pending.remove(index);
                    self.failed.remove(&card.id);
                    self.drafts.retain(|(form, _), _| *form != card.id);
                }
                _ => {}
            }
        }
        agent_forms::seed_with_coverage(&self.pending, &mut self.drafts, true);
    }

    pub(crate) fn is_sending(&self, form: &str) -> bool {
        self.sending.contains_key(form)
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(super) fn is_failed(&self, form: &str) -> bool {
        self.failed.contains(form)
    }

    #[cfg(test)]
    pub(super) fn sending_for_test(
        &mut self,
        form: &str,
        thread: &str,
        rx: Receiver<Result<DirectThread, Error>>,
    ) {
        let thread = thread.to_owned();
        self.sending.insert(form.into(), Sending { thread, rx });
    }

    /// Answers on their way belong to the former connection; what is typed stays.
    pub(super) fn drop_flights(&mut self) {
        self.sending.clear();
    }

    pub(super) fn is_composing(&self) -> bool {
        self.drafts
            .values()
            .any(|d| d.edit.is_composing() || d.custom.is_composing())
    }

    pub(crate) fn draft_mut(&mut self, id: &(String, String)) -> Option<&mut Draft> {
        self.drafts.get_mut(id)
    }

    pub(crate) fn custom_draft_mut(&mut self, id: &(String, String)) -> Option<&mut Draft> {
        agent_forms::reconcile_custom_focus(&self.pending, &mut self.drafts);
        let draft = self.drafts.get_mut(id)?;
        draft.custom_was_focused = true;
        Some(draft)
    }

    pub(crate) fn toggle(&mut self, id: &(String, String), value: &str, preserved: bool) {
        if !self.is_sending(&id.0) {
            agent_forms::toggle_multiselect_option(
                &self.pending,
                &mut self.drafts,
                id,
                value,
                preserved,
            );
        }
    }
}

/// A settled form never reopens: a response read before its answer may still show it waiting.
pub(super) fn keep_settled(thread: &mut DirectThread, known: &DirectThread) {
    let known: Vec<_> = known
        .messages
        .iter()
        .filter_map(|m| m.form.as_ref())
        .filter(|card| card.status != FormStatus::Pending)
        .collect();
    let cards = thread.messages.iter_mut().filter_map(|m| m.form.as_mut());
    for card in cards.filter(|card| card.status == FormStatus::Pending) {
        if let Some(settled) = known.iter().find(|known| known.id == card.id) {
            *card = (*settled).clone();
        }
    }
}

fn form(card: &FormCard) -> Form {
    Form {
        id: card.id.clone(),
        title: card.title.clone(),
        fields: card.fields.clone(),
        tool: None,
        kind: Some(FormKind::Question),
        infer_websearch: false,
        owner: FormOwner::OtherSession(card.session_id.clone()),
    }
}

/// Answers the form with its drafts, or dismisses it.
fn submit(s: &mut State, thread: &str, id: &str, dismiss: bool, tx: &mut Tx) {
    if s.shell.direct.unread.contains(thread) {
        return;
    }
    let forms = &mut s.shell.direct.forms;
    if forms.is_sending(id) {
        return;
    }
    let answer = if dismiss {
        None
    } else {
        agent_forms::reconcile_custom_focus(&forms.pending, &mut forms.drafts);
        let form = forms.pending.iter().find(|form| form.id == id);
        let Some(Ok(answer)) = form.map(|form| agent_forms::answer(form, &forms.drafts)) else {
            return;
        };
        Some(answer)
    };
    let Some(backend) = super::bound_active_backend(s) else {
        s.shell.direct.forms.failed.insert(id.to_owned());
        tx.instant();
        return;
    };
    #[cfg(test)]
    s.shell
        .direct
        .forms
        .test_requests
        .push((thread.to_owned(), id.to_owned(), answer.clone()));
    s.shell.direct.forms.failed.remove(id);
    tx.instant();
    let (out, rx) = bounded(1);
    let sending = Sending {
        thread: thread.to_owned(),
        rx,
    };
    s.shell.direct.forms.sending.insert(id.to_owned(), sending);
    let (thread, id, wake) = (thread.to_owned(), id.to_owned(), s.wake.clone());
    platform::spawn(async move {
        let result = direct::settle_form(&backend, &thread, &id, answer.as_ref()).await;
        let _ = out.send(result).await;
        wake();
    });
}

pub(super) fn poll(s: &mut State, backend: Option<&Backend>) -> bool {
    let mut changed = false;
    for (id, flight) in std::mem::take(&mut s.shell.direct.forms.sending) {
        let result = match flight.rx.try_recv() {
            Err(TryRecvError::Empty) => {
                s.shell.direct.forms.sending.insert(id, flight);
                continue;
            }
            Err(TryRecvError::Closed) => Err(Error::Unavailable),
            Ok(result) => result,
        };
        changed = true;
        let error = match result {
            Ok(thread) => {
                s.shell.direct.apply_thread(thread);
                continue;
            }
            Err(error) => error,
        };
        if error == Error::Unauthorized
            && let Some(backend) = backend
        {
            crate::shell::handle_unauthorized(s, backend);
        }
        // A conflict means another device or the conversation settled it: the refreshed card says so.
        if error != Error::Conflict {
            s.shell.direct.forms.failed.insert(id);
        }
        if matches!(&s.shell.direct.view, View::Thread(active) if *active == flight.thread) {
            s.shell.direct.thread_dirty = Some(flight.thread);
        }
        s.shell.direct.list_dirty = true;
    }
    changed
}

/// The editable form of a pending card.
pub(super) fn view(s: &State, thread: &str, card: &FormCard, scope: &Rc<()>) -> Option<El> {
    let forms = &s.shell.direct.forms;
    let form = forms.pending.iter().find(|form| form.id == card.id)?;
    let sending = forms.is_sending(&form.id);
    let unread = s.shell.direct.unread.contains(thread);
    let (fields, can_answer) = agent_form_view::direct_fields(scope, form, &forms.drafts, sending);
    let act = |dismiss: bool| {
        let (thread, id) = (thread.to_owned(), form.id.clone());
        screen::action_tx(scope, move |s, tx| submit(s, &thread, &id, dismiss, tx))
    };
    let submit_label = if sending {
        t("formRequest.submitting")
    } else {
        t("formRequest.submit")
    };
    let error = forms.failed.contains(&form.id).then(|| {
        form_controls::field_error(
            &format!("direct-form-error-{}", form.id),
            t("direct.error.send"),
        )
    });
    Some(theme::question_form(
        fields,
        error,
        form_controls::form_actions_row(
            layout::button_tx(t("formRequest.cancel"), sending || unread, act(true))
                .key(format!("direct-form-cancel-{}", form.id)),
            form_controls::primary_button_tx(
                &format!("direct-form-submit-{}", form.id),
                submit_label,
                sending || unread || !can_answer,
                act(false),
            ),
        ),
    ))
}

/// State badge of a settled card.
pub(super) fn settled_badge(card: &FormCard) -> Option<&'static str> {
    match card.status {
        FormStatus::Pending => None,
        FormStatus::Answered => Some(t("interruption.answered")),
        FormStatus::Cancelled => Some(t("interruption.noAnswer")),
    }
}

/// Questions of an answered card, each followed by the chosen answers.
pub(super) fn answered_text(card: &FormCard) -> Option<String> {
    let answer = card.answer.as_ref()?.as_object()?;
    let mut lines = Vec::new();
    for field in card.fields.iter().filter(|field| field["hidden"] != true) {
        let text = |key: &str| field[key].as_str().map(str::trim).filter(|v| !v.is_empty());
        lines.extend(
            text("description")
                .or_else(|| text("title"))
                .map(str::to_owned),
        );
        let values = field["key"].as_str().and_then(|key| answer.get(key));
        let shown: Vec<String> = match values {
            Some(Value::Array(values)) => values.iter().map(|v| answer_label(field, v)).collect(),
            Some(value) => vec![answer_label(field, value)],
            None => vec![t("interruption.noAnswer").to_owned()],
        };
        lines.extend(shown.into_iter().map(|answer| format!("• {answer}")));
    }
    Some(lines.join("\n"))
}

fn answer_label(field: &Value, value: &Value) -> String {
    match value {
        Value::Bool(true) => t("rune.yes").to_owned(),
        Value::Bool(false) => t("rune.no").to_owned(),
        Value::String(raw) => agent_forms::normalized_options(field)
            .iter()
            .find(|option| option.value == raw)
            .and_then(|option| option.label)
            .unwrap_or(raw)
            .to_owned(),
        other => other.to_string(),
    }
}
