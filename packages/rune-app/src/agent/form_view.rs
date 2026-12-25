mod external;
mod host;
mod multiselect;
mod scalar;
mod text;

use crate::{
    State,
    agent_api::{Form, FormOwner},
    agent_forms,
    strings::t,
};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, form_controls,
    layout::{self, Layout},
};
use std::rc::Rc;

use host::FormHost;

struct FieldContext<'a> {
    host: FormHost,
    scope: &'a Rc<()>,
    locked: bool,
    is_question: bool,
    field: &'a serde_json::Value,
    key: &'a str,
    identity: &'a (String, String),
    draft: &'a agent_forms::Draft,
    required: bool,
    field_name: &'a str,
    field_desc: Option<&'a str>,
    group_key: &'a str,
    container_key: &'a str,
    error_key: &'a str,
    error_text: Option<&'a str>,
    is_invalid: bool,
    short_caption: &'a str,
    short_desc: Option<&'a str>,
}

pub fn form_panel(s: &State, form: &Form) -> (El, El) {
    let Some(a) = s.agent.as_ref() else {
        return (rune::el(), rune::el());
    };
    let eval = agent_forms::evaluate_form(form, &a.drafts);
    let supported =
        eval.supported && !eval.has_unanswerable_active && !eval.has_invalid_hidden_active;
    let expected = a.observe_rendered_form(form, supported);
    (
        dock_fields(s, a, form, &eval),
        actions_with_eval(s, expected, eval.can_answer),
    )
}

#[cfg(test)]
pub fn fields(s: &State, form: &Form) -> El {
    let Some(a) = s.agent.as_ref() else {
        return rune::el();
    };
    let eval = agent_forms::evaluate_form(form, &a.drafts);
    dock_fields(s, a, form, &eval)
}

/// Fields of a question card in Direct, and whether its form can be sent.
pub(crate) fn direct_fields(
    scope: &Rc<()>,
    form: &Form,
    drafts: &agent_forms::Drafts,
    sending: bool,
) -> (El, bool) {
    let eval = agent_forms::evaluate_form(form, drafts);
    let view = FormFields {
        host: FormHost::Direct,
        scope,
        drafts,
        locked: sending,
        status: None,
    };
    (render_fields(view, form, &eval), eval.can_answer)
}

fn dock_fields(
    s: &State,
    a: &super::Ui,
    form: &Form,
    eval: &agent_forms::FormEvaluation<'_>,
) -> El {
    let view = FormFields {
        host: FormHost::Dock,
        scope: &s.input_scope,
        drafts: &a.drafts,
        locked: a.forms_mutating(),
        status: super::view::offline_status(a),
    };
    render_fields(view, form, eval)
}

struct FormFields<'a> {
    host: FormHost,
    scope: &'a Rc<()>,
    drafts: &'a agent_forms::Drafts,
    locked: bool,
    status: Option<El>,
}

fn render_fields(view: FormFields<'_>, form: &Form, eval: &agent_forms::FormEvaluation<'_>) -> El {
    let FormFields {
        host,
        scope,
        drafts,
        locked,
        status,
    } = view;
    let is_question = super::question_keys::is_question_form(form);
    let visible: Vec<(
        &serde_json::Value,
        &Result<Option<serde_json::Value>, agent_forms::ValidationError>,
    )> = eval
        .active
        .iter()
        .filter(|(f, _)| f["type"] == "external" || f["hidden"] != true)
        .map(|(f, res)| (*f, res))
        .collect();
    let display_title = text::form_display_title(form);
    let visible_count = visible.len();
    let single_field_title = (visible_count == 1)
        .then(|| text::field_title(visible[0].0))
        .flatten();
    let docked = host == FormHost::Dock;
    let promote_field_title =
        docked && text::is_generic_question_title(display_title) && single_field_title.is_some();
    let header_title = if promote_field_title {
        single_field_title.unwrap_or(display_title)
    } else {
        display_title
    };
    let header_required = visible_count == 1
        && (single_field_title.is_none() || promote_field_title)
        && !header_title.trim().is_empty()
        && agent_forms::field_required(visible[0].0);
    let eyebrow = match form.owner {
        FormOwner::Global(_) => t("interruption.projectRequest"),
        FormOwner::Session | FormOwner::OtherSession(_) => "",
    };
    let mut body = col().full_width().separate(Space::Sm);
    if docked {
        body = body.child(form_controls::form_header(
            eyebrow,
            header_title,
            header_required,
        ));
    } else if !text::is_generic_question_title(display_title) {
        body = body.child(form_controls::field_heading(display_title, header_required));
    }
    if let Some(status) = status {
        body = body.child(status);
    }
    if !eval.supported || eval.has_unanswerable_active || eval.has_invalid_hidden_active {
        body = body.child(form_controls::form_error(t("rune.unsupported_question")))
    }
    let untitled_count = visible
        .iter()
        .filter(|(f, _)| text::field_title(f).is_none())
        .count();
    let mut untitled_ordinal = 0usize;
    for (field, field_result) in visible {
        let key = field["key"].as_str().unwrap_or_default();
        let identity = (form.id.clone(), key.to_string());
        let ui_key = host.key(&form.id, key);
        let Some(d) = drafts.get(&identity) else {
            continue;
        };
        if text::field_title(field).is_none() {
            untitled_ordinal += 1;
        }
        let required = agent_forms::field_required(field);
        let (field_name, show_heading) = text::field_caption(
            field,
            header_title,
            visible_count,
            untitled_count,
            untitled_ordinal,
        );
        let show_heading = show_heading && !promote_field_title;
        let field_desc = text::field_description(field);
        if show_heading {
            body = body.child(form_controls::field_heading(&field_name, required));
        }
        if is_question {
            if let Some(raw_desc) = text::raw_field_description(field) {
                let prompt_key = format!(
                    "question-prompt:{}:{}:{}:{ui_key}",
                    form.id.len(),
                    form.id,
                    key.len()
                );
                body = body.child(form_controls::question_prompt_markdown(
                    &prompt_key,
                    raw_desc,
                ));
            }
        } else if let Some(desc) = field_desc {
            body = body.child(form_controls::question_prompt(desc));
        }
        let group_key = agent_forms::field_group_key(&ui_key);
        let container_key = agent_forms::field_container_key(&ui_key);
        let error_key = agent_forms::field_error_key(&ui_key);
        let validation_error = field_result
            .as_ref()
            .err()
            .and_then(|err| agent_forms::visible_validation_error_for(err, d));
        let error_text = validation_error.as_ref().map(text::validation_message);
        let is_invalid = error_text.is_some();
        let short_caption = text::bounded_note(&field_name, 160);
        let short_desc = field_desc.map(|desc| text::bounded_note(desc, 240));
        let ctx = FieldContext {
            host,
            scope,
            locked,
            is_question,
            field,
            key: &ui_key,
            identity: &identity,
            draft: d,
            required,
            field_name: &field_name,
            field_desc,
            group_key: &group_key,
            container_key: &container_key,
            error_key: &error_key,
            error_text: error_text.as_deref(),
            is_invalid,
            short_caption: &short_caption,
            short_desc: short_desc.as_deref(),
        };
        match field["type"].as_str() {
            Some("boolean") => {
                body = scalar::render_boolean(body, &ctx);
            }
            Some("string") if agent_forms::has_declared_options(field) => {
                body = body.child(scalar::render_string_options(&ctx));
            }
            Some("string" | "number" | "integer") => {
                body = scalar::render_free_input(body, &ctx);
            }
            Some("multiselect") => {
                body = body.child(multiselect::render_multiselect(&ctx));
            }
            Some("external") => {
                if let Some(el) = external::render_external(&ctx) {
                    body = body.child(el);
                }
            }
            _ => {}
        }
    }
    body
}

#[cfg(test)]
pub fn actions(s: &State, form: &Form) -> El {
    let Some(a) = s.agent.as_ref() else {
        return rune::el();
    };
    let can_answer = agent_forms::answer(form, &a.drafts).is_ok();
    let expected = a.observe_rendered_form(form, false);
    actions_with_eval(s, expected, can_answer)
}

fn actions_with_eval(
    s: &State,
    expected: Rc<super::question_keys::FormIdentity>,
    can_answer: bool,
) -> El {
    let Some(a) = s.agent.as_ref() else {
        return rune::el();
    };
    let scope = s.input_scope.clone();
    let cancel_expected = Rc::clone(&expected);
    let submit_label = if a.forms_mutating() {
        t("formRequest.submitting")
    } else {
        t("formRequest.submit")
    };
    form_controls::form_actions_row(
        layout::button_tx(
            t("formRequest.cancel"),
            a.forms_locked() || a.awaits_read(true, &expected.id),
            crate::screen::action_tx(&scope, move |s: &mut State, tx| {
                if let Some(a) = s.agent.as_mut()
                    && a.matches_rendered_form_identity(&cancel_expected)
                {
                    a.cancel_form(cancel_expected.id.clone());
                    tx.focus("pending-toggle", tx.focus_visible());
                }
            }),
        )
        .key("cancel-question"),
        form_controls::primary_button_tx(
            "answer-question",
            submit_label,
            a.forms_locked() || a.awaits_read(true, &expected.id) || !can_answer,
            crate::screen::action_tx(&scope, move |s: &mut State, tx| {
                if let Some(a) = s.agent.as_mut()
                    && a.matches_rendered_form_identity(&expected)
                {
                    a.answer_form(&expected.id);
                    tx.focus("pending-toggle", tx.focus_visible());
                }
            }),
        ),
    )
}
