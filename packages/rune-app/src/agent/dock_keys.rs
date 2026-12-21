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

fn dock_keys_blocked(s: &State, scope: &Rc<()>) -> bool {
    !s.current_scope(scope)
        || s.screen.is_launcher()
        || crate::shell::shortcuts::modal_open(s)
        || crate::shell::shortcuts::overlay_open(s)
        || crate::shell::shortcuts::any_editor_composing(s)
}

pub(super) fn handle_preview_key(
    s: &mut State,
    scope: &Rc<()>,
    rtl: bool,
    event: &KeyEvent,
    tx: &mut Tx,
) -> bool {
    if dock_keys_blocked(s, scope) {
        return false;
    }
    if let Some(handled) =
        super::question_keys::handle_preview_key(s, event, in_text_field(s, tx), tx)
    {
        return handled;
    }
    if tx.key_repeat() {
        return false;
    }
    let Some(a) = s.agent.as_ref() else {
        return false;
    };
    if a.picker {
        return false;
    }
    let selected_permission = a.permissions.iter().find(|p| p.id == a.selected);
    let selected_form = a.forms.iter().find(|f| f.id == a.selected).map(|f| {
        (
            f.id.clone(),
            crate::agent_forms::answer(f, &a.drafts).is_ok(),
        )
    });
    if selected_permission.is_none() && selected_form.is_none() {
        return false;
    }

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

    if event.mods.alt
        && !event.mods.ctrl
        && !event.mods.cmd
        && !event.mods.shift
        && !event.mods.logo
        && matches!(event.key, Key::Left | Key::Right)
    {
        let forward = if rtl {
            event.key == Key::Left
        } else {
            event.key == Key::Right
        };
        return step_pending_request(s, forward);
    }

    false
}

pub(super) fn handle_key(s: &mut State, scope: &Rc<()>, event: &KeyEvent, tx: &mut Tx) -> bool {
    if dock_keys_blocked(s, scope) {
        return false;
    }
    if super::question_keys::handle_key(s, event, in_text_field(s, tx), tx) {
        return true;
    }
    if tx.key_repeat() {
        return false;
    }
    let Some(a) = s.agent.as_ref() else {
        return false;
    };
    if a.picker {
        return false;
    }
    let selected_permission = a.permissions.iter().find(|p| p.id == a.selected);
    let selected_form = a
        .forms
        .iter()
        .find(|f| f.id == a.selected)
        .map(|f| f.id.clone());
    if selected_permission.is_none() && selected_form.is_none() {
        return false;
    }

    let primary_mod = event.mods.ctrl || event.mods.cmd;
    if in_text_field(s, tx) || primary_mod || event.mods.alt || event.mods.logo {
        return false;
    }

    if !event.mods.shift {
        match &event.key {
            Key::Text(ch) if ch == "[" => return step_pending_request(s, false),
            Key::Text(ch) if ch == "]" => return step_pending_request(s, true),
            _ => {}
        }
    }

    if a.dock_collapsed {
        return false;
    }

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
