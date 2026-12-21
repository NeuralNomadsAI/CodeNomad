//! Question-choice keyboard ergonomics for the interruption dock.
//!
//! Matches OpenCode v2.6.6 (`packages/core/src/tool/plugin/question.ts` and
//! `packages/desktop/crates/session-view/src/dock/question/`) while keeping all provenance
//! decisions in [`guard::is_question_form`].

mod guard;

pub(super) use guard::QuestionKeyGuard;

use super::{
    Ui,
    dock_keys::primary_command_mods,
    focus::{FocusedChoice, focused_form_choice, focused_form_field_index},
};
use crate::{
    State,
    agent_api::Form,
    agent_forms::{self, Draft, Drafts},
};
use guard::is_question_form;
use rune::{Key, KeyEvent, Tx};
use serde_json::Value;

fn digit_char_index(ch: char) -> Option<usize> {
    matches!(ch, '1'..='9').then(|| (ch as usize) - ('1' as usize))
}

fn digit_option(event: &KeyEvent, tx: &Tx) -> Option<usize> {
    if !event.mods.shift
        && let Some(idx) = tx
            .physical_key()
            .and_then(crate::platform::keyboard::physical_slot)
            .and_then(digit_char_index)
    {
        return Some(idx);
    }
    let Key::Text(text) = &event.key else {
        return None;
    };
    let mut chars = text.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    digit_char_index(ch)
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

fn field_answered(form: &Form, field: &Value, drafts: &Drafts) -> bool {
    field["key"]
        .as_str()
        .and_then(|key| drafts.get(&(form.id.clone(), key.to_owned())))
        .is_some_and(|draft| field_has_answer(field, draft))
}

fn first_unanswered_index(form: &Form, drafts: &Drafts) -> Option<usize> {
    form.fields
        .iter()
        .position(|field| !field_answered(form, field, drafts))
}

fn can_submit_by_enter(form: &Form, drafts: &Drafts) -> bool {
    agent_forms::answer(form, drafts).is_ok() && first_unanswered_index(form, drafts).is_none()
}

fn focus_and_reveal(key: String, tx: &mut Tx) {
    tx.focus(key.clone(), true);
    tx.scroll_into_view(key);
}

fn next_question_focus_key(a: &Ui, form_id: &str, next_idx: usize) -> Option<String> {
    let form = a.forms.iter().find(|f| f.id == form_id)?;
    let next_field = form.fields.get(next_idx)?;
    let next_draft = next_field["key"]
        .as_str()
        .and_then(|key| a.drafts.get(&(form.id.clone(), key.to_owned())));
    field_focus_key(next_field, next_draft)
}

fn is_interaction_key(event: &KeyEvent, in_text: bool) -> bool {
    let mods = event.mods;
    if in_text {
        if primary_command_mods(mods) {
            return matches!(event.key, Key::Command('v' | 'x' | 'z'))
                || matches!(&event.key, Key::Text(t) if t.eq_ignore_ascii_case("v")
                    || t.eq_ignore_ascii_case("x")
                    || t.eq_ignore_ascii_case("z"));
        }
        return !mods.ctrl
            && !mods.cmd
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

fn selected_question(a: &Ui) -> Option<&Form> {
    if a.dock_collapsed || a.permissions.iter().any(|p| p.id == a.selected) {
        return None;
    }
    a.forms
        .iter()
        .find(|f| f.id == a.selected && is_question_form(f))
}

fn stale_requalified_form(a: &Ui) -> Option<&Form> {
    if a.dock_collapsed
        || !a.has_rendered_question()
        || a.permissions.iter().any(|p| p.id == a.selected)
    {
        return None;
    }
    a.forms
        .iter()
        .find(|f| f.id == a.selected && !is_question_form(f))
}

fn is_answer_button_key(event: &KeyEvent, tx: &Tx) -> bool {
    tx.focused() == Some("answer-question")
        && !event.mods.ctrl
        && !event.mods.cmd
        && !event.mods.alt
        && !event.mods.logo
        && (event.key == Key::Enter || matches!(&event.key, Key::Text(ch) if ch == " "))
}

fn submit_selected_form(s: &mut State, form_id: &str, tx: &mut Tx) {
    if let Some(a) = s.agent.as_mut() {
        a.answer_form(form_id);
    }
    tx.focus("pending-toggle", tx.focus_visible());
}

/// Handles Question-specific preview keys (`answer-question` keyboard guard,
/// `Ctrl+Enter`/`Cmd+Enter` arrival guard, `Enter`/`Shift+Enter` on Question choice cards,
/// and interaction tracking).
pub(super) fn handle_preview_key(
    s: &mut State,
    event: &KeyEvent,
    in_text: bool,
    tx: &mut Tx,
) -> Option<bool> {
    let a = s.agent.as_ref()?;
    let Some(form) = selected_question(a) else {
        // A rendered Question replaced or requalified into a non-Question Form before the next
        // render must block stale keyboard submissions until the new Form has painted.
        let form = stale_requalified_form(a)?;
        if is_answer_button_key(event, tx)
            || (primary_command_mods(event.mods) && !event.mods.shift && event.key == Key::Enter)
            || (!in_text
                && !event.mods.ctrl
                && !event.mods.cmd
                && !event.mods.alt
                && !event.mods.logo
                && event.key == Key::Enter
                && focused_form_choice(form, &a.drafts, tx.focused()).is_some())
        {
            return Some(true);
        }
        return None;
    };
    let rendered_matches = a.rendered_question_matches(form);

    // Guard keyboard activation of the static Submit button before interaction tracking so Space
    // or Enter on a replaced Question cannot bypass or lift the 800 ms window.
    if is_answer_button_key(event, tx) {
        if tx.key_repeat()
            || !rendered_matches
            || a.forms_locked()
            || !a.allow_question_submit_key(form, tx.clock())
        {
            return Some(true);
        }
        return None;
    }

    if !tx.key_repeat() && rendered_matches && is_interaction_key(event, in_text) {
        a.note_question_interaction_active();
        return None;
    }

    if primary_command_mods(event.mods) && !event.mods.shift && event.key == Key::Enter {
        if tx.key_repeat() || !rendered_matches {
            return Some(true);
        }
        if a.forms_locked() || agent_forms::answer(form, &a.drafts).is_err() {
            return Some(true);
        }
        if !a.allow_question_submit_key(form, tx.clock()) {
            return Some(true);
        }
        let form_id = form.id.clone();
        submit_selected_form(s, &form_id, tx);
        return Some(true);
    }

    if in_text
        || event.mods.ctrl
        || event.mods.cmd
        || event.mods.alt
        || event.mods.logo
        || event.key != Key::Enter
    {
        return None;
    }

    let choice = focused_form_choice(form, &a.drafts, tx.focused())?;
    if tx.key_repeat() || !rendered_matches || a.forms_locked() {
        return Some(true);
    }

    let form_id = form.id.clone();
    let field_count = form.fields.len();

    if event.mods.shift {
        if let Some(a) = s.agent.as_mut() {
            match choice {
                FocusedChoice::Radio {
                    field_key, value, ..
                } => {
                    a.choose_form_option(&form_id, &field_key, &value);
                }
                FocusedChoice::Checkbox {
                    field_key,
                    value,
                    preserved_custom,
                    ..
                } => {
                    a.toggle_multiselect_option(&form_id, &field_key, &value, preserved_custom);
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
    if field_idx + 1 < field_count {
        let next_focus = if let Some(a) = s.agent.as_mut() {
            a.note_question_interaction_active();
            if let FocusedChoice::Radio {
                field_key, value, ..
            } = choice
            {
                a.choose_form_option(&form_id, &field_key, &value);
            }
            next_question_focus_key(a, &form_id, field_idx + 1)
        } else {
            None
        };
        if let Some(key) = next_focus {
            focus_and_reveal(key, tx);
        }
        return Some(true);
    }

    if !a.allow_question_submit_key(form, tx.clock()) {
        return Some(true);
    }

    let mut jump_to = None;
    if let Some(a) = s.agent.as_mut() {
        if let FocusedChoice::Radio {
            field_key, value, ..
        } = choice
        {
            a.choose_form_option(&form_id, &field_key, &value);
        }
        let outcome = a.forms.iter().find(|f| f.id == form_id).map(|f| {
            if can_submit_by_enter(f, &a.drafts) {
                Ok(())
            } else {
                Err(first_unanswered_index(f, &a.drafts)
                    .filter(|&missing| missing != field_idx)
                    .and_then(|missing| next_question_focus_key(a, &form_id, missing)))
            }
        });
        match outcome {
            Some(Ok(())) => {
                a.answer_form(&form_id);
                tx.focus("pending-toggle", tx.focus_visible());
            }
            Some(Err(Some(key))) => jump_to = Some(key),
            _ => {}
        }
    }
    if let Some(key) = jump_to {
        focus_and_reveal(key, tx);
    }
    Some(true)
}

enum DigitPlan {
    JumpCustom {
        form_id: String,
        custom_key: String,
    },
    ToggleMulti {
        form_id: String,
        field_key: String,
        value: String,
        option_key: String,
    },
    PickSingle {
        form_id: String,
        field_key: String,
        value: String,
        option_key: String,
        field_idx: usize,
        field_count: usize,
    },
}

fn plan_digit_key(
    a: &Ui,
    form: &Form,
    digit_idx: usize,
    focused: Option<&str>,
) -> Option<DigitPlan> {
    let target_idx = focused_form_field_index(form, &a.drafts, focused)
        .or_else(|| (form.fields.len() == 1).then_some(0))?;
    let field = form.fields.get(target_idx)?;
    let field_key = field["key"].as_str()?;
    let options = agent_forms::normalized_options(field);
    let allow_custom = field["custom"] == true;
    let is_multi = field["type"] == "multiselect";

    if digit_idx == options.len() && allow_custom {
        if is_multi
            && a.drafts
                .get(&(form.id.clone(), field_key.to_owned()))
                .is_some_and(|d| d.oversized_multiselect_default)
        {
            return None;
        }
        return Some(DigitPlan::JumpCustom {
            form_id: form.id.clone(),
            custom_key: agent_forms::custom_editor_key(field_key),
        });
    }

    let value = options.get(digit_idx)?.value.to_owned();
    if is_multi {
        let option_key = agent_forms::multi_option_key(field_key, &value);
        return Some(DigitPlan::ToggleMulti {
            form_id: form.id.clone(),
            field_key: field_key.to_owned(),
            value,
            option_key,
        });
    }

    let option_key = agent_forms::string_option_key(field_key, &value);
    Some(DigitPlan::PickSingle {
        form_id: form.id.clone(),
        field_key: field_key.to_owned(),
        value,
        option_key,
        field_idx: target_idx,
        field_count: form.fields.len(),
    })
}

/// Handles Question-specific bubbled keys (`1–9` choice/custom selection and bare `Enter`
/// from non-button Question containers).
pub(super) fn handle_key(s: &mut State, event: &KeyEvent, in_text: bool, tx: &mut Tx) -> bool {
    let primary_mod = event.mods.ctrl || event.mods.cmd;
    if in_text || primary_mod || event.mods.alt || event.mods.logo {
        return false;
    }
    let Some(a) = s.agent.as_ref() else {
        return false;
    };
    let Some(form) = selected_question(a) else {
        if stale_requalified_form(a).is_some()
            && (digit_option(event, tx).is_some() || (event.key == Key::Enter && !event.mods.shift))
        {
            return true;
        }
        return false;
    };
    let rendered_matches = a.rendered_question_matches(form);
    let locked = a.forms_locked();

    if let Some(digit_idx) = digit_option(event, tx) {
        if tx.key_repeat() || !rendered_matches || locked {
            return true;
        }
        let Some(plan) = plan_digit_key(a, form, digit_idx, tx.focused()) else {
            return false;
        };
        match plan {
            DigitPlan::JumpCustom {
                form_id,
                custom_key,
            } => {
                a.note_question_interaction(&form_id);
                focus_and_reveal(custom_key, tx);
                return true;
            }
            DigitPlan::ToggleMulti {
                form_id,
                field_key,
                value,
                option_key,
            } => {
                let Some(a) = s.agent.as_mut() else {
                    return false;
                };
                if !a.toggle_multiselect_option(&form_id, &field_key, &value, false) {
                    return false;
                }
                focus_and_reveal(option_key, tx);
                return true;
            }
            DigitPlan::PickSingle {
                form_id,
                field_key,
                value,
                option_key,
                field_idx,
                field_count,
            } => {
                if field_count == 1 {
                    if !a.allow_question_submit_key(form, tx.clock()) {
                        return true;
                    }
                    if let Some(a) = s.agent.as_mut() {
                        a.choose_form_option(&form_id, &field_key, &value);
                        let valid = a
                            .forms
                            .iter()
                            .find(|f| f.id == form_id)
                            .is_some_and(|f| agent_forms::answer(f, &a.drafts).is_ok());
                        if valid {
                            a.answer_form(&form_id);
                            tx.focus("pending-toggle", tx.focus_visible());
                        } else {
                            focus_and_reveal(option_key, tx);
                        }
                    }
                    return true;
                }
                let next_focus = if let Some(a) = s.agent.as_mut() {
                    a.choose_form_option(&form_id, &field_key, &value);
                    if field_idx + 1 < field_count {
                        next_question_focus_key(a, &form_id, field_idx + 1).or(Some(option_key))
                    } else {
                        Some(option_key)
                    }
                } else {
                    None
                };
                if let Some(key) = next_focus {
                    focus_and_reveal(key, tx);
                }
                return true;
            }
        }
    }

    if event.key == Key::Enter && !event.mods.shift {
        if tx.key_repeat() || !rendered_matches || locked {
            return true;
        }
        if !a.allow_question_submit_key(form, tx.clock()) {
            return true;
        }
        if can_submit_by_enter(form, &a.drafts) {
            let form_id = form.id.clone();
            submit_selected_form(s, &form_id, tx);
        } else if let Some(missing) = first_unanswered_index(form, &a.drafts)
            && let Some(key) = next_question_focus_key(a, &form.id, missing)
        {
            focus_and_reveal(key, tx);
        }
        return true;
    }

    false
}
