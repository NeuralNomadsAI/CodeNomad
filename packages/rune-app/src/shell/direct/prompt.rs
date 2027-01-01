//! The thread's reply prompt: multi-line, with the composer's send and new-line keys, and its
//! paste and drop of files.
use super::{files, submit_draft_reply};
use crate::{State, settings::matches_shortcut, strings::t};
use rune::{El, KeyEvent, TextEdit, Tx};
use rune_theme_codenomad::{layout, shell::direct as theme};

pub(super) fn input(draft: &TextEdit, takes_files: bool, scope: &std::rc::Rc<()>) -> El {
    let (edit_scope, key_scope) = (scope.clone(), scope.clone());
    let mut input = layout::composer_input(draft, t("direct.reply.placeholder"))
        .key(theme::REPLY_INPUT_KEY)
        .label(t("direct.reply.placeholder"))
        .on_edit(move |s: &mut State| {
            if s.current_scope(&edit_scope) {
                s.shell.direct.active_draft_mut()
            } else {
                &mut s.rejected_edit
            }
        })
        .on_input_key(move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && key(s, event, tx)
        });
    if takes_files {
        let paste_scope = scope.clone();
        input = input.on_input_paste(move |s: &mut State, content, _| {
            !s.current_scope(&paste_scope) || files::paste(s, content)
        });
        let drop_scope = scope.clone();
        #[cfg(not(target_arch = "wasm32"))]
        {
            input = input.on_drop_files(move |s: &mut State, paths, _| {
                if s.current_scope(&drop_scope) {
                    files::drop_paths(s, paths);
                }
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            input = input.on_drop_file_handles(move |s: &mut State, handles, _| {
                if s.current_scope(&drop_scope) {
                    files::drop_handles(s, handles);
                }
            });
        }
    }
    input
}

fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.shell.direct.active_draft_mut().is_composing() {
        return false;
    }
    if matches_shortcut(s, "prompt-newline", event, tx) {
        s.shell.direct.active_draft_mut().insert("\n");
    } else if matches_shortcut(s, "prompt-send", event, tx) {
        if !tx.key_repeat() {
            submit_draft_reply(s, tx);
        }
    } else {
        return false;
    }
    true
}
