//! Question-choice keyboard ergonomics for the interruption dock.
//!
//! Matches OpenCode v2.6.6 (`packages/core/src/tool/plugin/question.ts` and
//! `packages/desktop/crates/session-view/src/dock/question/`) within what CodeNomad's
//! `agent_api::Form` exposes without modifying the client/server crates.

mod guard;

pub(super) use guard::QuestionKeyGuard;

use super::Ui;
use crate::{
    State,
    agent_api::Form,
    agent_forms::{self, Draft, Drafts},
};
use guard::{RenderedQuestion, rendered_question};
use rune::{Key, KeyEvent, Tx};
use serde_json::Value;

fn digit_option(event: &KeyEvent) -> Option<usize> {
    let Key::Text(text) = &event.key else {
        return None;
    };
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() || !matches!(ch, '1'..='9') {
        return None;
    }
    Some((ch as usize) - ('1' as usize))
}

enum FocusedChoice {
    Radio {
        field_idx: usize,
        field_key: String,
        value: String,
    },
    Checkbox {
        field_idx: usize,
        field_key: String,
        value: String,
        preserved_custom: bool,
    },
}

fn focused_choice(form: &Form, drafts: &Drafts, focused: Option<&str>) -> Option<FocusedChoice> {
    let focused = focused?;
    for (field_idx, field) in form.fields.iter().enumerate() {
        let Some(field_key) = field["key"].as_str() else {
            continue;
        };
        let options = agent_forms::normalized_options(field);
        match field["type"].as_str() {
            Some("string") => {
                if let Some(option) = options
                    .into_iter()
                    .find(|o| agent_forms::string_option_key(field_key, o.value) == focused)
                {
                    return Some(FocusedChoice::Radio {
                        field_idx,
                        field_key: field_key.to_owned(),
                        value: option.value.to_owned(),
                    });
                }
            }
            Some("multiselect") => {
                if let Some(option) = options
                    .into_iter()
                    .find(|o| agent_forms::multi_option_key(field_key, o.value) == focused)
                {
                    return Some(FocusedChoice::Checkbox {
                        field_idx,
                        field_key: field_key.to_owned(),
                        value: option.value.to_owned(),
                        preserved_custom: false,
                    });
                }
                if let Some(raw) = drafts
                    .get(&(form.id.clone(), field_key.to_owned()))
                    .and_then(|d| {
                        d.preserved_custom
                            .iter()
                            .take(64)
                            .find(|raw| agent_forms::multi_option_key(field_key, raw) == focused)
                    })
                {
                    return Some(FocusedChoice::Checkbox {
                        field_idx,
                        field_key: field_key.to_owned(),
                        value: raw.clone(),
                        preserved_custom: true,
                    });
                }
            }
            _ => {}
        }
    }
    None
}

fn focused_field_index(form: &Form, drafts: &Drafts, focused: Option<&str>) -> Option<usize> {
    let focused = focused?;
    for (field_idx, field) in form.fields.iter().enumerate() {
        let Some(field_key) = field["key"].as_str() else {
            continue;
        };
        if focused == agent_forms::field_group_key(field_key)
            || focused == agent_forms::field_container_key(field_key)
            || focused == agent_forms::clear_option_key(field_key)
        {
            return Some(field_idx);
        }
        let options = agent_forms::normalized_options(field);
        let in_options = match field["type"].as_str() {
            Some("string") => options.iter().any(|o| {
                agent_forms::string_option_key(field_key, o.value) == focused
                    || (o.description.is_some()
                        && agent_forms::option_desc_reveal_key(field_key, o.value) == focused)
            }),
            Some("multiselect") => {
                options.iter().any(|o| {
                    agent_forms::multi_option_key(field_key, o.value) == focused
                        || (o.description.is_some()
                            && agent_forms::option_desc_reveal_key(field_key, o.value) == focused)
                }) || drafts
                    .get(&(form.id.clone(), field_key.to_owned()))
                    .is_some_and(|d| {
                        d.preserved_custom
                            .iter()
                            .take(64)
                            .any(|raw| agent_forms::multi_option_key(field_key, raw) == focused)
                    })
            }
            _ => false,
        };
        if in_options {
            return Some(field_idx);
        }
    }
    None
}

fn field_focus_key(field: &Value, draft: Option<&Draft>) -> Option<String> {
    let field_key = field["key"].as_str()?;
    let options = agent_forms::normalized_options(field);
    match field["type"].as_str() {
        Some("string") => {
            if let Some(choice) = draft.and_then(|d| d.choice.as_deref())
                && options.iter().any(|o| o.value == choice)
            {
                return Some(agent_forms::string_option_key(field_key, choice));
            }
            if let Some(first) = options.first() {
                return Some(agent_forms::string_option_key(field_key, first.value));
            }
            (field["custom"] == true).then(|| agent_forms::custom_editor_key(field_key))
        }
        Some("multiselect") => {
            if let Some(first) = options.first() {
                return Some(agent_forms::multi_option_key(field_key, first.value));
            }
            if let Some(raw) = draft.and_then(|d| d.preserved_custom.first()) {
                return Some(agent_forms::multi_option_key(field_key, raw));
            }
            (field["custom"] == true).then(|| agent_forms::custom_editor_key(field_key))
        }
        _ => None,
    }
}

fn field_has_answer(field: &Value, draft: &Draft) -> bool {
    match field["type"].as_str() {
        Some("string") => {
            !draft.custom.text.trim().is_empty()
                || draft.choice.is_some()
                || (!draft.is_dirty() && draft.has_string_value)
        }
        Some("multiselect") => {
            !draft.selected.is_empty()
                || !draft.preserved_custom_selected.is_empty()
                || !draft.custom_multiselect_values().is_empty()
        }
        _ => false,
    }
}

fn can_submit_by_enter(form: &Form, drafts: &Drafts) -> bool {
    if agent_forms::answer(form, drafts).is_err() {
        return false;
    }
    if form.fields.len() == 1 {
        return form.fields[0]["key"]
            .as_str()
            .and_then(|key| drafts.get(&(form.id.clone(), key.to_owned())))
            .is_some_and(|draft| field_has_answer(&form.fields[0], draft));
    }
    true
}

fn toggle_multiselect_choice(
    a: &mut Ui,
    form_id: &str,
    field_key: &str,
    value: &str,
    preserved_custom: bool,
) -> bool {
    let identity = (form_id.to_owned(), field_key.to_owned());
    let Some(oversized) = a
        .drafts
        .get(&identity)
        .map(|d| d.oversized_multiselect_default)
    else {
        return false;
    };
    if oversized {
        return false;
    }
    if let Some(d) = a.drafts.get_mut(&identity)
        && (d.custom.focused || d.custom_was_focused)
    {
        d.custom.focused = false;
        d.custom_was_focused = true;
    }
    a.reconcile_custom_focus();
    let Some(d) = a.drafts.get_mut(&identity) else {
        return false;
    };
    if preserved_custom {
        d.toggle_preserved_custom(value);
    } else {
        d.toggle(value);
    }
    true
}

fn focus_and_reveal(key: String, tx: &mut Tx) {
    tx.focus(key.clone(), true);
    tx.scroll_into_view(key);
}

fn advance_to_question(a: &Ui, form: &Form, next_idx: usize, tx: &mut Tx) {
    let Some(next_field) = form.fields.get(next_idx) else {
        return;
    };
    let next_draft = next_field["key"]
        .as_str()
        .and_then(|key| a.drafts.get(&(form.id.clone(), key.to_owned())));
    if let Some(target_key) = field_focus_key(next_field, next_draft) {
        focus_and_reveal(target_key, tx);
    }
}

fn is_interaction_key(event: &KeyEvent, in_text: bool) -> bool {
    let mods = event.mods;
    if in_text {
        let primary = mods.ctrl || mods.cmd;
        if primary && !mods.alt && !mods.logo {
            return matches!(event.key, Key::Command('v' | 'x' | 'z'))
                || matches!(&event.key, Key::Text(t) if t.eq_ignore_ascii_case("v")
                    || t.eq_ignore_ascii_case("x")
                    || t.eq_ignore_ascii_case("z"));
        }
        return !primary
            && !mods.alt
            && !mods.logo
            && matches!(event.key, Key::Text(_) | Key::Backspace | Key::Delete);
    }
    if mods.ctrl || mods.cmd || mods.alt || mods.logo {
        return false;
    }
    matches!(
        event.key,
        Key::Up
            | Key::Down
            | Key::Left
            | Key::Right
            | Key::Home
            | Key::End
            | Key::Tab
            | Key::PageUp
            | Key::PageDown
    ) || matches!(&event.key, Key::Text(ch) if ch == " ")
}

struct ActiveQuestion {
    form: Form,
    rendered_key: RenderedQuestion,
    rendered_matches: bool,
    locked: bool,
}

fn active_question(s: &State) -> Option<ActiveQuestion> {
    let a = s.agent.as_ref()?;
    if a.dock_collapsed || a.permissions.iter().any(|p| p.id == a.selected) {
        return None;
    }
    let form = a.forms.iter().find(|f| f.id == a.selected)?;
    let rendered_key = rendered_question(form, &a.drafts)?;
    let rendered_matches = a.rendered_question_matches(&rendered_key);
    Some(ActiveQuestion {
        form: form.clone(),
        rendered_key,
        rendered_matches,
        locked: a.forms_locked(),
    })
}

/// Handles Question-specific preview keys (`Ctrl+Enter`/`Cmd+Enter` arrival guard,
/// `Enter`/`Shift+Enter` on Question choice cards, and interaction tracking).
pub(super) fn handle_preview_key(
    s: &mut State,
    event: &KeyEvent,
    in_text: bool,
    tx: &mut Tx,
) -> Option<bool> {
    let ActiveQuestion {
        form,
        rendered_key,
        rendered_matches,
        locked,
    } = active_question(s)?;

    if !tx.key_repeat() && rendered_matches && is_interaction_key(event, in_text) {
        if let Some(a) = s.agent.as_ref() {
            a.note_question_interaction_rendered();
        }
        return None;
    }

    let primary_mod = event.mods.ctrl || event.mods.cmd;
    if primary_mod
        && !event.mods.alt
        && !event.mods.shift
        && !event.mods.logo
        && event.key == Key::Enter
    {
        if tx.key_repeat() || !rendered_matches {
            return Some(true);
        }
        let valid = s
            .agent
            .as_ref()
            .is_some_and(|a| agent_forms::answer(&form, &a.drafts).is_ok());
        if locked || !valid {
            return Some(false);
        }
        let allowed = s
            .agent
            .as_ref()
            .is_some_and(|a| a.allow_question_submit_key(&rendered_key, tx.clock()));
        if !allowed {
            return Some(true);
        }
        if let Some(a) = s.agent.as_mut() {
            a.answer_form(&form.id);
        }
        tx.focus("pending-toggle", tx.focus_visible());
        return Some(true);
    }

    if in_text || primary_mod || event.mods.alt || event.mods.logo || event.key != Key::Enter {
        return None;
    }

    let choice = focused_choice(&form, &s.agent.as_ref()?.drafts, tx.focused())?;
    if tx.key_repeat() || !rendered_matches || locked {
        return Some(true);
    }

    if event.mods.shift {
        if let Some(a) = s.agent.as_mut() {
            a.note_question_interaction_rendered();
            match choice {
                FocusedChoice::Radio {
                    field_key, value, ..
                } => {
                    if let Some(d) = a.drafts.get_mut(&(form.id.clone(), field_key)) {
                        d.choose_option(&value);
                    }
                }
                FocusedChoice::Checkbox {
                    field_key,
                    value,
                    preserved_custom,
                    ..
                } => {
                    toggle_multiselect_choice(a, &form.id, &field_key, &value, preserved_custom);
                }
            }
        }
        return Some(true);
    }

    let field_idx = match &choice {
        FocusedChoice::Radio { field_idx, .. } | FocusedChoice::Checkbox { field_idx, .. } => {
            *field_idx
        }
    };
    if field_idx + 1 < form.fields.len() {
        if let Some(a) = s.agent.as_mut() {
            a.note_question_interaction_rendered();
            if let FocusedChoice::Radio {
                field_key, value, ..
            } = choice
                && let Some(d) = a.drafts.get_mut(&(form.id.clone(), field_key))
            {
                d.choose_option(&value);
            }
            advance_to_question(a, &form, field_idx + 1, tx);
        }
        return Some(true);
    }

    let allowed = s
        .agent
        .as_ref()
        .is_some_and(|a| a.allow_question_submit_key(&rendered_key, tx.clock()));
    if !allowed {
        return Some(true);
    }

    if let Some(a) = s.agent.as_mut() {
        if let FocusedChoice::Radio {
            field_key, value, ..
        } = choice
            && let Some(d) = a.drafts.get_mut(&(form.id.clone(), field_key))
        {
            d.choose_option(&value);
        }
        if can_submit_by_enter(&form, &a.drafts) {
            a.answer_form(&form.id);
            tx.focus("pending-toggle", tx.focus_visible());
        }
    }
    Some(true)
}

/// Handles Question-specific bubbled keys (`1–9` choice/custom selection and bare `Enter`
/// from non-button Question containers).
pub(super) fn handle_key(s: &mut State, event: &KeyEvent, in_text: bool, tx: &mut Tx) -> bool {
    let primary_mod = event.mods.ctrl || event.mods.cmd;
    if in_text || primary_mod || event.mods.alt || event.mods.logo {
        return false;
    }
    let Some(active) = active_question(s) else {
        return false;
    };

    if let Some(digit_idx) = digit_option(event) {
        return handle_digit_key(s, &active, digit_idx, tx);
    }

    if event.key == Key::Enter && !event.mods.shift {
        if tx.key_repeat() || !active.rendered_matches || active.locked {
            return true;
        }
        let allowed = s
            .agent
            .as_ref()
            .is_some_and(|a| a.allow_question_submit_key(&active.rendered_key, tx.clock()));
        if !allowed {
            return true;
        }
        if let Some(a) = s.agent.as_mut()
            && can_submit_by_enter(&active.form, &a.drafts)
        {
            a.answer_form(&active.form.id);
            tx.focus("pending-toggle", tx.focus_visible());
            return true;
        }
    }

    false
}

fn handle_digit_key(s: &mut State, active: &ActiveQuestion, digit_idx: usize, tx: &mut Tx) -> bool {
    let form = &active.form;
    if tx.key_repeat() || !active.rendered_matches || active.locked {
        return true;
    }
    let target_idx = {
        let Some(a) = s.agent.as_ref() else {
            return false;
        };
        focused_field_index(form, &a.drafts, tx.focused())
            .or_else(|| (form.fields.len() == 1).then_some(0))
    };
    let Some(target_idx) = target_idx else {
        return false;
    };
    let Some(field) = form.fields.get(target_idx) else {
        return false;
    };
    let Some(field_key) = field["key"].as_str() else {
        return false;
    };
    let options = agent_forms::normalized_options(field);
    let option_count = options.len();
    let allow_custom = field["custom"] == true;
    let is_multi = field["type"] == "multiselect";

    if digit_idx == option_count && allow_custom {
        let Some(a) = s.agent.as_ref() else {
            return false;
        };
        if is_multi
            && a.drafts
                .get(&(form.id.clone(), field_key.to_owned()))
                .is_some_and(|d| d.oversized_multiselect_default)
        {
            return false;
        }
        a.note_question_interaction_rendered();
        focus_and_reveal(agent_forms::custom_editor_key(field_key), tx);
        return true;
    }

    let Some(option) = options.get(digit_idx) else {
        return false;
    };
    let value = option.value.to_owned();

    if is_multi {
        let Some(a) = s.agent.as_mut() else {
            return false;
        };
        if !toggle_multiselect_choice(a, &form.id, field_key, &value, false) {
            return false;
        }
        a.note_question_interaction_rendered();
        focus_and_reveal(agent_forms::multi_option_key(field_key, &value), tx);
        return true;
    }

    if form.fields.len() == 1 {
        let allowed = s
            .agent
            .as_ref()
            .is_some_and(|a| a.allow_question_submit_key(&active.rendered_key, tx.clock()));
        if !allowed {
            return true;
        }
        if let Some(a) = s.agent.as_mut() {
            a.note_question_interaction_rendered();
            if let Some(d) = a.drafts.get_mut(&(form.id.clone(), field_key.to_owned())) {
                d.choose_option(&value);
            }
            if agent_forms::answer(form, &a.drafts).is_ok() {
                a.answer_form(&form.id);
                tx.focus("pending-toggle", tx.focus_visible());
            } else {
                focus_and_reveal(agent_forms::string_option_key(field_key, &value), tx);
            }
        }
        return true;
    }

    if let Some(a) = s.agent.as_mut() {
        a.note_question_interaction_rendered();
        if let Some(d) = a.drafts.get_mut(&(form.id.clone(), field_key.to_owned())) {
            d.choose_option(&value);
        }
        if target_idx + 1 < form.fields.len() {
            advance_to_question(a, form, target_idx + 1, tx);
        } else {
            focus_and_reveal(agent_forms::string_option_key(field_key, &value), tx);
        }
    }
    true
}
