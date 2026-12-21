//! Dock-level keyboard dispatch for pending permissions, Forms and Questions.

use crate::State;
use rune::{Key, KeyEvent, Tx};
use std::rc::Rc;

fn in_text_field(s: &State, tx: &Tx) -> bool {
    let focused = tx.focused();
    if matches!(focused, Some("input" | "file-editor"))
        || focused.is_some_and(|key| {
            key.starts_with("field-") || key.starts_with("custom-") || key.starts_with("reason-")
        })
        || super::focused_field_key(s).is_some()
    {
        return true;
    }
    #[cfg(target_arch = "wasm32")]
    if focused
        .and_then(|key| key.strip_prefix("input-"))
        .is_some_and(|epoch| epoch.parse().ok() == Some(s.web_composer_input_epoch))
    {
        return true;
    }
    false
}

fn step_pending_request(s: &mut State, forward: bool) -> bool {
    let Some(a) = s.agent.as_mut() else {
        return false;
    };
    let ids = a.ids();
    if ids.len() <= 1 {
        return false;
    }
    let current = ids.iter().position(|id| *id == a.selected).unwrap_or(0);
    let next = if forward {
        (current + 1).min(ids.len() - 1)
    } else {
        current.saturating_sub(1)
    };
    if next != current {
        a.step_request(ids[next].clone());
    }
    true
}

/// Matches the platform primary command modifier (`Ctrl` on Windows/Linux, `Cmd` on macOS where
/// Rune sets `cmd` alongside `logo`) while rejecting standalone `logo` and `Ctrl+Win`/`Ctrl+Cmd`.
pub(super) fn primary_command_mods(mods: rune::Mods) -> bool {
    (mods.ctrl || mods.cmd) && !mods.alt && (!mods.logo || (mods.cmd && !mods.ctrl))
}

fn dock_keys_blocked(s: &State, scope: &Rc<()>, tx: &Tx) -> bool {
    !s.current_scope(scope)
        || s.screen.is_launcher()
        || tx.focus_within("composer")
        || crate::shell::shortcuts::modal_open(s)
        || crate::shell::shortcuts::overlay_open(s)
        || crate::shell::shortcuts::any_editor_composing(s)
}

fn rendered_request_matches(a: &super::Ui) -> bool {
    if let Some(p) = a.permissions.iter().find(|p| p.id == a.selected) {
        a.rendered_permission_matches(p)
    } else if let Some(f) = a.forms.iter().find(|f| f.id == a.selected) {
        a.rendered_form_matches(f)
    } else {
        false
    }
}

fn step_preview_key(s: &mut State, rtl: bool, event: &KeyEvent, tx: &Tx) -> bool {
    !tx.key_repeat()
        && event.mods.alt
        && !event.mods.ctrl
        && !event.mods.cmd
        && !event.mods.shift
        && !event.mods.logo
        && matches!(event.key, Key::Left | Key::Right)
        && step_pending_request(
            s,
            if rtl {
                event.key == Key::Left
            } else {
                event.key == Key::Right
            },
        )
}

pub(super) fn handle_preview_key(
    s: &mut State,
    scope: &Rc<()>,
    rtl: bool,
    event: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    if dock_keys_blocked(s, scope, tx) {
        return false;
    }
    let in_text = in_text_field(s, tx);
    let unrendered_action = {
        let Some(a) = s.agent.as_ref() else {
            return false;
        };
        if a.picker {
            return false;
        }
        let selected_permission = a.permissions.iter().find(|p| p.id == a.selected);
        let selected_form = selected_permission
            .is_none()
            .then(|| a.forms.iter().find(|f| f.id == a.selected))
            .flatten();
        if selected_permission.is_none() && selected_form.is_none() {
            return false;
        }
        if !a.dock_collapsed && !rendered_request_matches(a) {
            let no_cmd = !event.mods.ctrl && !event.mods.cmd && !event.mods.alt && !event.mods.logo;
            let stale_submit =
                (primary_command_mods(event.mods) && !event.mods.shift && event.key == Key::Enter)
                    || (no_cmd
                        && matches!(
                            tx.focused(),
                            Some(
                                "answer-question"
                                    | "cancel-question"
                                    | "allow_once"
                                    | "allow_always"
                                    | "reject"
                            )
                        )
                        && (event.key == Key::Enter
                            || matches!(&event.key, Key::Text(ch) if ch == " ")))
                    || (!in_text
                        && no_cmd
                        && event.key == Key::Enter
                        && selected_form.is_some_and(|f| {
                            super::focus::focused_form_choice(f, &a.drafts, tx.focused()).is_some()
                        }));
            Some(stale_submit)
        } else {
            None
        }
    };
    if let Some(consume) = unrendered_action {
        return consume || step_preview_key(s, rtl, event, tx);
    }

    if let Some(handled) = super::question_keys::handle_preview_key(s, event, in_text, tx) {
        return handled;
    }
    if tx.key_repeat() {
        return false;
    }
    let Some(a) = s.agent.as_ref() else {
        return false;
    };
    let selected_permission = a.permissions.iter().find(|p| p.id == a.selected);
    let selected_form = selected_permission
        .is_none()
        .then(|| {
            a.forms.iter().find(|f| f.id == a.selected).map(|f| {
                (
                    f.id.clone(),
                    crate::agent_forms::answer(f, &a.drafts).is_ok(),
                )
            })
        })
        .flatten();

    if !a.dock_collapsed && !event.mods.shift && event.key == Key::Enter {
        if let Some(permission) = selected_permission {
            if (event.mods.ctrl || event.mods.cmd) && !event.mods.alt && !event.mods.logo {
                let id = permission.id.clone();
                let reason_focused = a.reasons.get(&id).is_some_and(|e| e.focused)
                    || tx.focus_within(&format!("reason-{id}"));
                let decision = if reason_focused { "reject" } else { "once" };
                let sent = s
                    .agent
                    .as_mut()
                    .is_some_and(|a| a.reply_permission(id, decision));
                if sent {
                    tx.focus("pending-toggle", tx.focus_visible());
                }
                return sent;
            }
        } else if primary_command_mods(event.mods)
            && let Some((id, valid)) = selected_form
        {
            if !a.forms_locked() && valid {
                if let Some(a) = s.agent.as_mut() {
                    a.answer_form(&id);
                }
                tx.focus("pending-toggle", tx.focus_visible());
                return true;
            }
            return false;
        }
    }

    step_preview_key(s, rtl, event, tx)
}

pub(super) fn handle_key(s: &mut State, scope: &Rc<()>, event: &KeyEvent, tx: &mut Tx) -> bool {
    if dock_keys_blocked(s, scope, tx) {
        return false;
    }
    let in_text = in_text_field(s, tx);
    if in_text || event.mods.ctrl || event.mods.cmd || event.mods.alt || event.mods.logo {
        return false;
    }
    let (collapsed, rendered_matches) = {
        let Some(a) = s.agent.as_ref() else {
            return false;
        };
        if a.picker {
            return false;
        }
        let has_selected = a.permissions.iter().any(|p| p.id == a.selected)
            || a.forms.iter().any(|f| f.id == a.selected);
        if !has_selected {
            return false;
        }
        (a.dock_collapsed, rendered_request_matches(a))
    };

    if !tx.key_repeat() && !event.mods.shift {
        match &event.key {
            Key::Text(ch) if ch == "[" => return step_pending_request(s, false),
            Key::Text(ch) if ch == "]" => return step_pending_request(s, true),
            _ => {}
        }
    }

    if collapsed {
        return false;
    }

    if !rendered_matches {
        return super::question_keys::is_digit_key(event, tx)
            || (!event.mods.shift && matches!(event.key, Key::Enter | Key::Escape))
            || matches!(
                &event.key,
                Key::Text(ch)
                    if (!event.mods.shift && matches!(ch.as_str(), "y" | "a" | "n" | "d"))
                        || (event.mods.shift && ch == "A")
            );
    }

    if super::question_keys::handle_key(s, event, in_text, tx) {
        return true;
    }
    if tx.key_repeat() {
        return false;
    }
    let Some(a) = s.agent.as_ref() else {
        return false;
    };
    let selected_permission = a.permissions.iter().find(|p| p.id == a.selected);
    let selected_form = selected_permission
        .is_none()
        .then(|| {
            a.forms
                .iter()
                .find(|f| f.id == a.selected)
                .map(|f| f.id.clone())
        })
        .flatten();

    if let Some(permission) = selected_permission {
        let decision = match &event.key {
            Key::Text(ch) if !event.mods.shift && (ch == "y" || ch == "a") => Some("once"),
            Key::Text(ch) if event.mods.shift && ch == "A" => Some("always"),
            Key::Text(ch) if !event.mods.shift && (ch == "n" || ch == "d") => Some("reject"),
            Key::Escape if !event.mods.shift => Some("reject"),
            _ => None,
        };
        if let Some(decision) = decision {
            let id = permission.id.clone();
            let sent = s
                .agent
                .as_mut()
                .is_some_and(|a| a.reply_permission(id, decision));
            if sent {
                tx.focus("pending-toggle", tx.focus_visible());
            }
            return sent;
        }
        return false;
    }

    if let Some(id) = selected_form
        && !a.forms_locked()
        && !event.mods.shift
        && event.key == Key::Escape
    {
        if let Some(a) = s.agent.as_mut() {
            a.cancel_form(id);
        }
        tx.focus("pending-toggle", tx.focus_visible());
        return true;
    }

    false
}
