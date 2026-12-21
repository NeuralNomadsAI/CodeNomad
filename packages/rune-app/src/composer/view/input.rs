use super::super::{picker::Item, send};
use crate::{State, strings::t};
use rune::{Key, KeyEvent, Tx};
use rune_theme_codenomad::layout;

pub(crate) fn enter_shell_mode(s: &mut State, tx: &mut Tx) {
    #[cfg(target_arch = "wasm32")]
    super::super::web_bang::clear();
    s.composer.shell_mode = true;
    s.composer.agent_picker = None;
    s.composer.thinking_picker = None;
    s.composer.builtin_slash.notice = None;
    s.composer.mark_edited();
    s.composer.bump_draft_epoch(&s.draft);
    s.composer.picker.reset();
    layout::announce_polite(tx, t("promptInput.overlay.shellModeActive"));
    super::super::draft_changed(s, tx);
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn enter_shell_from_edit(s: &mut State, tx: &mut Tx, web_bang: bool) -> bool {
    if web_bang
        && !s.composer.shell_mode
        && !s.composer_editing_locked()
        && !s.composer.device.busy()
        && !s.draft.is_composing()
        && s.composer.draft_was_empty.get()
        && s.draft.text == "!"
        && s.draft.range() == (1, 1)
    {
        s.draft.clear();
        s.composer.draft_was_empty.set(true);
        enter_shell_mode(s, tx);
        return true;
    }
    false
}

pub(crate) fn changed(s: &mut State, tx: &mut Tx) {
    sync_after_edit(s, tx, true);
}

pub(super) fn attachment_removed(s: &mut State, tx: &mut Tx) {
    sync_after_edit(s, tx, false);
}

fn sync_after_edit(s: &mut State, tx: &mut Tx, allow_open_picker: bool) {
    s.composer.device.cancel_pending_input();
    #[cfg(target_arch = "wasm32")]
    if enter_shell_from_edit(s, tx, super::super::web_bang::take()) {
        return;
    }
    s.composer.bump_draft_epoch(&s.draft);
    s.composer.device.clear_notice();
    s.composer.builtin_slash.notice = None;
    s.composer.sync_undo_prefill_after_edit(&s.draft.text);
    s.composer.draft_was_empty.set(s.draft.text.is_empty());
    if s.composer.shell_mode {
        s.composer.picker.reset();
    } else if allow_open_picker {
        s.composer
            .picker
            .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
    } else {
        s.composer
            .picker
            .draft_updated(&s.draft, &s.composer.draft, &s.reads, &s.wake);
    }
    super::super::draft_changed(s, tx);
}

pub(super) fn choose(s: &mut State, tx: &mut Tx, index: usize, tab: bool, path_only: bool) {
    if s.composer.device.busy() || s.draft.is_composing() {
        return;
    }
    if let Some((range, path, lines)) = s
        .composer
        .picker
        .pending_file_range(&s.draft, index, tab, path_only)
    {
        super::super::line_snapshot::start(s, range, path, lines, tx);
        return;
    }
    let is_media = matches!(s.composer.picker.entries.get(index), Some(Item::Media(_)));
    let adds_part = s.composer.picker.attachments_supported()
        && match s.composer.picker.entries.get(index) {
            Some(Item::File(_) | Item::FileRange(_, _)) => !tab,
            Some(Item::Agent(_) | Item::Skill(_)) => true,
            _ => false,
        };
    if adds_part && s.composer.draft.active_count(&s.draft) >= super::super::draft::MAX_PARTS {
        layout::announce_polite(tx, t("promptInput.attachFiles.errorTitle"));
        return;
    }
    let guard_draft = adds_part || (is_media && !tab && s.composer.picker.attachments_supported());
    let previous = guard_draft.then(|| (s.draft.clone(), s.composer.draft.clone()));
    if s.composer
        .picker
        .choose(&mut s.draft, &mut s.composer.draft, index, tab, path_only)
    {
        if let Some((edit, draft)) = previous
            && (!super::super::attachment_draft_admissible(s)
                || (is_media && !super::super::long_paste::prompt_body_admissible(s)))
        {
            s.draft = edit;
            s.composer.draft = draft;
            s.composer
                .picker
                .changed(&s.draft, &s.composer.draft, &s.reads, &s.wake);
            layout::announce_polite(tx, t("promptInput.attachFiles.errorTitle"));
            return;
        }
        if tab && s.composer.picker.open() {
            changed(s, tx);
        } else {
            s.composer.device.cancel_pending_input();
            s.composer.bump_draft_epoch(&s.draft);
            super::super::draft_changed(s, tx);
        }
    } else if is_media {
        s.composer
            .picker
            .draft_updated(&s.draft, &s.composer.draft, &s.reads, &s.wake);
    }
}

pub(super) fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    use super::super::shortcuts::Action;
    if s.draft.is_composing() {
        return false;
    }
    if !s.screen.is_launcher()
        && super::super::shortcuts::is_session_busy(s)
        && Action::Background.matches(s, event, tx)
    {
        if !tx.key_repeat() {
            crate::chat::background_session(s);
        }
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if event.edit_command() == Some('v') {
        super::super::clipboard::request(s, tx);
        return true;
    }
    if s.composer.device.busy()
        && (event.key == Key::Enter
            || Action::Send.matches(s, event, tx)
            || Action::Alternate.matches(s, event, tx)
            || Action::Newline.matches(s, event, tx))
    {
        return true;
    }
    if event.mods == rune::Mods::default()
        && event.key == Key::Escape
        && s.composer.device.has_range_snapshot()
    {
        if !tx.key_repeat() {
            s.composer.device.cancel_range_snapshot();
        }
        return true;
    }
    if tx.key_repeat()
        && !s.composer.shell_mode
        && event.key == Key::Enter
        && (s.composer.picker.blocks_send()
            || s.composer.picker.selected_command(&s.draft.text).is_some())
    {
        return true;
    }
    if !s.composer.shell_mode
        && !s.composer_editing_locked()
        && !s.composer.device.busy()
        && s.draft.text.is_empty()
        && s.draft.range() == (0, 0)
        && !event.mods.ctrl
        && !event.mods.cmd
        && !event.mods.alt
        && !event.mods.logo
        && matches!(&event.key, Key::Text(text) if text == "!")
    {
        enter_shell_mode(s, tx);
        return true;
    }
    if !s.composer.shell_mode
        && matches!(event.key, Key::Backspace | Key::Delete)
        && s.composer
            .draft
            .delete_mention(&mut s.draft, event.key == Key::Backspace)
    {
        changed(s, tx);
        return true;
    }
    if s.composer.picker.open() {
        if s.composer.picker.key(&s.draft.text, event, tx) {
            return true;
        }
        if !s.composer.picker.entries.is_empty() {
            if matches!(event.key, Key::Enter | Key::Tab) {
                if !(event.mods.alt || event.mods.ctrl || event.mods.cmd || event.mods.logo) {
                    choose(
                        s,
                        tx,
                        s.composer.picker.selected,
                        event.key == Key::Tab,
                        event.key == Key::Enter && event.mods.shift,
                    );
                }
                return true;
            }
            if Action::Send.matches(s, event, tx)
                || Action::Alternate.matches(s, event, tx)
                || Action::Newline.matches(s, event, tx)
            {
                return true;
            }
        } else if s.composer.picker.blocks_send()
            && (matches!(event.key, Key::Enter | Key::Tab)
                || Action::Send.matches(s, event, tx)
                || Action::Alternate.matches(s, event, tx)
                || Action::Newline.matches(s, event, tx))
        {
            return true;
        } else if matches!(event.key, Key::Enter | Key::Tab)
            || Action::Send.matches(s, event, tx)
            || Action::Alternate.matches(s, event, tx)
            || Action::Newline.matches(s, event, tx)
        {
            s.composer.picker.close(&s.draft.text);
        }
    }
    if s.composer.shell_mode {
        if Action::ExitShell.matches(s, event, tx) {
            if !tx.key_repeat() && !s.composer_editing_locked() {
                s.composer.exit_shell_mode();
                s.composer.picker.reset();
            }
            return true;
        }
        if event.key == Key::Backspace && s.draft.text.is_empty() && s.draft.range() == (0, 0) {
            s.composer.exit_shell_mode();
            s.composer.picker.reset();
            return true;
        }
    }
    if event.mods == rune::Mods::default()
        && event.key == Key::Escape
        && s.composer.live_voice.is_open()
    {
        if !tx.key_repeat() {
            super::super::live_voice::dismiss(s);
        }
        return true;
    }
    if super::super::speech::handle_escape(s, event, tx) {
        return true;
    }
    if super::super::btw::handle_escape(s, event, tx) {
        return true;
    }
    if event.mods == rune::Mods::default()
        && event.key == Key::Escape
        && super::super::recall::is_active(s)
        && !s.composer.device.busy()
    {
        if !tx.key_repeat() {
            super::super::recall::restore(s);
            s.composer.picker.reset();
        }
        return true;
    }
    if !s.screen.is_launcher()
        && super::super::shortcuts::is_session_busy(s)
        && Action::SessionAbort.matches(s, event, tx)
    {
        if !tx.key_repeat() {
            super::super::shortcuts::confirm_escape_abort(s, tx);
        }
        return true;
    }
    if !super::super::shortcuts::is_session_busy(s) && Action::Blur.matches(s, event, tx) {
        if !tx.key_repeat() {
            s.composer.escape_abort_at = None;
            s.draft.focused = false;
            rune_theme_codenomad::layout::clear_focus(tx);
        }
        return true;
    }
    for (action, older) in [(Action::PreviousPrompt, true), (Action::NextPrompt, false)] {
        if action.matches(s, event, tx) && super::super::recall::step(s, older, false, tx) {
            return true;
        }
    }
    if !s.composer.picker.open()
        && !s.shell.has_menu_open()
        && !super::super::menu::more_open(s)
        && !crate::settings::transcript_filters::is_open(s)
        && Action::Clear.matches(s, event, tx)
    {
        if !tx.key_repeat() {
            super::super::menu::clear(s, tx);
        }
        true
    } else if s.composer.shell_mode {
        if Action::Newline.matches(s, event, tx) {
            if !s.composer_editing_locked() {
                s.draft.insert("\n");
                changed(s, tx);
            }
            true
        } else if Action::Send.matches(s, event, tx) {
            if !tx.key_repeat() {
                send(s, tx, false);
            }
            true
        } else if Action::Alternate.matches(s, event, tx) || event.key == Key::Enter {
            true
        } else {
            super::super::menu::jump_key(s, event, tx)
        }
    } else if Action::Alternate.matches(s, event, tx) {
        if !tx.key_repeat() {
            send(s, tx, true);
        }
        true
    } else if Action::Newline.matches(s, event, tx) {
        if !s.composer_editing_locked() {
            s.draft.insert("\n");
            changed(s, tx);
        }
        true
    } else if Action::Send.matches(s, event, tx) {
        if !tx.key_repeat() {
            send(s, tx, false);
        }
        true
    } else if !s.composer.picker.open() {
        super::super::menu::jump_key(s, event, tx)
    } else {
        false
    }
}
