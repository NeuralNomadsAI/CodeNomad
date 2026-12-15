use crate::State;
use rune::{Key, KeyEvent, PhysicalInput, PhysicalKeyCode, Tx};
use std::rc::Rc;

pub(super) type Read = Rc<()>;

pub fn physical(s: &mut State, event: &PhysicalInput, tx: &mut Tx) -> bool {
    let PhysicalInput::Key {
        key: PhysicalKeyCode::KeyV,
        mods,
        pressed: true,
        repeat,
        ..
    } = *event
    else {
        return false;
    };
    if !mods.primary()
        || (KeyEvent {
            key: Key::Command('v'),
            mods,
        })
        .edit_command()
            != Some('v')
    {
        return false;
    }
    if !repeat {
        request(s, tx);
    }
    true
}

fn finish_request(
    s: &mut State,
    owner: &Read,
    scope: &Rc<()>,
    draft_epoch: u64,
    text: &str,
    range: (usize, usize),
    content: &rune::clipboard::ClipboardContent,
    tx: &mut Tx,
) {
    if !s
        .composer
        .device
        .clipboard
        .as_ref()
        .is_some_and(|id| Rc::ptr_eq(id, owner))
    {
        return;
    }
    s.composer.device.clipboard = None;
    if !s.current_scope(scope)
        || s.composer.sync_draft_epoch(&s.draft) != draft_epoch
        || s.draft.text != text
        || s.draft.range() != range
    {
        return;
    }
    if super::device::paste(s, content) || content.text().is_empty() {
        return;
    }
    if !super::long_paste::paste(s, content.text(), tx) {
        let literals: Vec<_> = super::literal::ranges(&s.draft).collect();
        s.draft.paste(content.text());
        if s.draft.text != text || !super::literal::ranges(&s.draft).eq(literals) {
            super::view::changed(s, tx);
        }
    }
}

pub fn request(s: &mut State, tx: &mut Tx) {
    if !s.composer_active() || s.composer_editing_locked() || s.composer.device.clipboard.is_some()
    {
        return;
    }
    let owner = Rc::new(());
    let scope = s.input_scope.clone();
    let draft_epoch = s.composer.sync_draft_epoch(&s.draft);
    let text = s.draft.text.clone();
    let range = s.draft.range();
    s.composer.device.clipboard = Some(owner.clone());
    tx.read_clipboard(move |s: &mut State, content, tx| {
        finish_request(s, &owner, &scope, draft_epoch, &text, range, content, tx);
    });
}

pub(crate) fn apply_edit_action(s: &mut State, action: &str, tx: &mut Tx) {
    if !s.composer_active() || s.composer_editing_locked() {
        return;
    }
    match action {
        "undo" => {
            if s.draft.history_len().0 > 0 {
                s.draft.undo();
                super::view::changed(s, tx);
            }
        }
        "redo" => {
            if s.draft.history_len().1 > 0 {
                s.draft.redo();
                super::view::changed(s, tx);
            }
        }
        "paste" => {
            tx.focus("composer", false);
            request(s, tx);
        }
        "cut" | "copy" => {
            let (a, b) = s.draft.range();
            if a != b
                && let Some(text) = s.draft.text.get(a..b)
            {
                crate::chat::tools::children::note_clipboard_write();
                tx.copy(text);
                if action == "cut" {
                    s.draft.insert("");
                    super::view::changed(s, tx);
                }
            }
        }
        "select-all" => {
            let before = s.draft.range();
            s.draft.set_selection(0, s.draft.text.len());
            if s.draft.range() != before {
                s.composer.device.cancel_clipboard();
                s.composer.sync_draft_epoch(&s.draft);
            }
        }
        _ => {}
    }
}

pub fn menu(
    s: &mut State,
    point: (f32, f32),
    look: rune_theme_codenomad::layout::PopupMenuLook,
    tx: &mut Tx,
) {
    let scope = s.input_scope.clone();
    let (a, b) = s.draft.range();
    rune_theme_codenomad::layout::editor_menu(
        tx,
        point,
        a != b,
        look,
        move |s: &mut State, action, tx| {
            if !s.current_scope(&scope) || s.composer.editing_locked() {
                return;
            }
            if let Some(action) = action {
                apply_edit_action(s, action, tx);
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Phase;
    use rune::{Env, Mods, Runtime};

    /// Rune's synthetic primary modifier: Command on macOS and iOS, Ctrl elsewhere.
    fn primary_mods() -> Mods {
        Mods {
            cmd: true,
            ..Mods::default()
        }
    }

    fn key_v(mods: Mods, repeat: bool) -> PhysicalInput {
        PhysicalInput::Key {
            key: PhysicalKeyCode::KeyV,
            mods,
            pressed: true,
            repeat,
            text: None,
            consumed_mods: Mods::default(),
        }
    }

    fn ready_state() -> State {
        let mut s = crate::init();
        s.phase = Phase::Ready;
        s
    }

    fn composer_runtime(clipboard_text: &str) -> Runtime<State> {
        let mut rt = Runtime::new(
            ready_state(),
            crate::view,
            (800.0, 600.0),
            Env::new(false, 1.0),
        );
        let clipboard = rune::clipboard::memory();
        clipboard.set_text(clipboard_text);
        rt.use_clipboard(&clipboard);
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("composer", false));
        rt.frame(0.0);
        rt
    }

    #[test]
    fn physical_rejects_unmodified_shift_altgr_and_ctrl_shift_v() {
        let altgr = Mods {
            ctrl: true,
            alt: true,
            cmd: !cfg!(target_os = "macos"),
            ..Mods::default()
        };
        let ctrl_shift = Mods {
            ctrl: true,
            shift: true,
            cmd: !cfg!(target_os = "macos"),
            ..Mods::default()
        };
        let primary_shift = Mods {
            shift: true,
            ..primary_mods()
        };
        for mods in [
            Mods::default(),
            Mods {
                shift: true,
                ..Mods::default()
            },
            altgr,
            Mods { cmd: true, ..altgr },
            ctrl_shift,
            primary_shift,
        ] {
            let mut s = ready_state();
            let mut tx = Tx::default();
            assert!(
                !physical(&mut s, &key_v(mods, false), &mut tx),
                "unexpectedly matched {mods:?}"
            );
            assert!(
                s.composer.device.clipboard.is_none(),
                "unexpected clipboard request for {mods:?}"
            );
        }
    }

    #[test]
    fn physical_accepts_primary_v_and_requests_clipboard() {
        let mut s = ready_state();
        let mut tx = Tx::default();
        assert!(physical(&mut s, &key_v(primary_mods(), false), &mut tx));
        assert!(s.composer.device.clipboard.is_some());

        let mut repeated = ready_state();
        let mut repeat_tx = Tx::default();
        assert!(physical(
            &mut repeated,
            &key_v(primary_mods(), true),
            &mut repeat_tx
        ));
        assert!(repeated.composer.device.clipboard.is_none());
    }

    #[test]
    fn typing_lowercase_and_uppercase_v_inserts_letters_without_pasting() {
        let mut rt = composer_runtime("PASTED_CLIPBOARD");

        let plain = Mods::default();
        rt.physical_key_input(
            key_v(plain, false),
            KeyEvent {
                key: Key::Text("v".into()),
                mods: plain,
            },
            Some('v'),
        );
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(rt.state.draft.text, "v");
        assert!(rt.state.composer.device.clipboard.is_none());

        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        rt.physical_key_input(
            key_v(shift, false),
            KeyEvent {
                key: Key::Text("V".into()),
                mods: shift,
            },
            Some('v'),
        );
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(rt.state.draft.text, "vV");
        assert!(rt.state.composer.device.clipboard.is_none());
    }

    #[test]
    fn altgr_and_primary_shift_v_do_not_paste_but_primary_v_pastes_once() {
        let mut rt = composer_runtime("PASTED_CLIPBOARD");

        let altgr = Mods {
            ctrl: true,
            alt: true,
            cmd: !cfg!(target_os = "macos"),
            ..Mods::default()
        };
        rt.physical_key_input(
            key_v(altgr, false),
            KeyEvent {
                key: Key::Command('v'),
                mods: altgr,
            },
            Some('v'),
        );
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(rt.state.draft.text, "");
        assert!(rt.state.composer.device.clipboard.is_none());

        let primary_shift = Mods {
            shift: true,
            ..primary_mods()
        };
        rt.physical_key_input(
            key_v(primary_shift, false),
            KeyEvent {
                key: Key::Command('v'),
                mods: primary_shift,
            },
            Some('v'),
        );
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(rt.state.draft.text, "");
        assert!(rt.state.composer.device.clipboard.is_none());

        let primary = primary_mods();
        rt.physical_key_input(
            key_v(primary, false),
            KeyEvent {
                key: Key::Command('v'),
                mods: primary,
            },
            Some('v'),
        );
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(rt.state.draft.text, "PASTED_CLIPBOARD");
        assert!(rt.state.composer.device.clipboard.is_none());
    }

    #[test]
    fn primary_v_with_the_transcript_focused_pastes_into_the_composer() {
        let mut rt = composer_runtime("PASTED_CLIPBOARD");
        rt.on_key = Some(crate::shell::keys);
        rt.update(|_, tx| tx.focus("history", false));
        rt.frame(0.0);
        let primary = primary_mods();
        rt.physical_key_input(
            key_v(primary, false),
            KeyEvent {
                key: Key::Command('v'),
                mods: primary,
            },
            Some('v'),
        );
        rt.frame(0.0);
        rt.frame(0.0);
        assert_eq!(rt.state.draft.text, "PASTED_CLIPBOARD");
        assert!(rt.state.draft.focused);
    }

    #[test]
    fn draft_review_identical_primary_paste_keeps_late_confirmation_authority() {
        let mut rt = composer_runtime("same");
        rt.update(|s, _| {
            s.draft = rune::TextEdit::new("same");
            s.draft.set_selection(0, 4);
            s.composer.restore_unconfirmed(
                crate::composer::UnconfirmedPrompt::fixture_unedited_text(
                    "msg_same".into(),
                    "same",
                ),
            );
        });
        rt.update(|s, tx| request(s, tx));
        rt.frame(0.0);
        rt.frame(0.0);
        assert!(!rt.state.composer.device.busy());
        assert_eq!(rt.state.draft.text, "same");
        crate::composer::confirm_unconfirmed_id(&mut rt.state, "msg_same");
        assert!(rt.state.draft.text.is_empty());
    }

    #[test]
    fn clipboard_paste_rejects_text_and_selection_aba_returns_and_isolates_replacement_wait() {
        let mut s = ready_state();
        let mut tx = Tx::default();
        s.draft = rune::TextEdit::new("hello");
        s.draft.set_caret(5);

        // 1. Selection move A -> B -> A observed between requests rejects the stale paste.
        let owner1 = Rc::new(());
        let scope1 = s.input_scope.clone();
        let epoch1 = s.composer.sync_draft_epoch(&s.draft);
        s.composer.device.clipboard = Some(owner1.clone());
        s.draft.set_caret(0);
        let _ = s.composer.sync_draft_epoch(&s.draft);
        s.draft.set_caret(5);
        finish_request(
            &mut s,
            &owner1,
            &scope1,
            epoch1,
            "hello",
            (5, 5),
            &rune::clipboard::ClipboardContent::from("STALE"),
            &mut tx,
        );
        assert_eq!(s.draft.text, "hello");
        assert!(!s.composer.device.busy());

        // 2. Editing text A -> B -> A immediately releases the old wait so a new paste can start,
        // and the late callback from the first request cannot release or perturb the second request.
        let owner_old = Rc::new(());
        let scope_old = s.input_scope.clone();
        let epoch_old = s.composer.sync_draft_epoch(&s.draft);
        s.composer.device.clipboard = Some(owner_old.clone());
        s.draft.insert("x");
        crate::composer::view::changed(&mut s, &mut tx);
        assert!(!s.composer.device.busy());
        s.draft.set_selection(5, 6);
        s.draft.insert("");
        crate::composer::view::changed(&mut s, &mut tx);
        assert_eq!(s.draft.text, "hello");

        let owner_new = Rc::new(());
        let scope_new = s.input_scope.clone();
        let epoch_new = s.composer.sync_draft_epoch(&s.draft);
        s.composer.device.clipboard = Some(owner_new.clone());

        // Old callback arrives late: must not paste and must not clear owner_new's pending wait.
        finish_request(
            &mut s,
            &owner_old,
            &scope_old,
            epoch_old,
            "hello",
            (5, 5),
            &rune::clipboard::ClipboardContent::from("OLD"),
            &mut tx,
        );
        assert_eq!(s.draft.text, "hello");
        assert!(s.composer.device.busy());

        // Active callback completes cleanly.
        finish_request(
            &mut s,
            &owner_new,
            &scope_new,
            epoch_new,
            "hello",
            (5, 5),
            &rune::clipboard::ClipboardContent::from(" world"),
            &mut tx,
        );
        assert_eq!(s.draft.text, "hello world");
        assert!(!s.composer.device.busy());
    }

    #[test]
    fn renew_scope_releases_stale_clipboard_wait_without_perturbing_next_paste() {
        let mut s = ready_state();
        let mut tx = Tx::default();
        s.draft = rune::TextEdit::new("same");
        s.draft.set_caret(4);

        let owner1 = Rc::new(());
        let scope1 = s.input_scope.clone();
        let epoch1 = s.composer.sync_draft_epoch(&s.draft);
        s.composer.device.clipboard = Some(owner1.clone());
        s.renew_scope();
        assert!(!s.composer.device.busy());

        // A new paste in the renewed scope accepts identical content cleanly.
        let owner2 = Rc::new(());
        let scope2 = s.input_scope.clone();
        let epoch2 = s.composer.sync_draft_epoch(&s.draft);
        s.composer.device.clipboard = Some(owner2.clone());

        finish_request(
            &mut s,
            &owner1,
            &scope1,
            epoch1,
            "same",
            (4, 4),
            &rune::clipboard::ClipboardContent::from("STALE"),
            &mut tx,
        );
        assert_eq!(s.draft.text, "same");
        assert!(s.composer.device.busy());

        finish_request(
            &mut s,
            &owner2,
            &scope2,
            epoch2,
            "same",
            (4, 4),
            &rune::clipboard::ClipboardContent::from("same"),
            &mut tx,
        );
        assert_eq!(s.draft.text, "samesame");
        assert!(!s.composer.device.busy());
    }
}
