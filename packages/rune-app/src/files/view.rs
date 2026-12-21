use crate::{State, screen, strings::t};
use rune::El;
use rune_theme_codenomad::{
    button, document_reader as theme,
    layout::{self, Layout},
};

mod actions;
mod attach;
mod content_search;
mod editor;
mod markdown;
mod reader;
mod search;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub(super) mod transfer;
mod tree;

pub(super) use actions::{
    Actions, can_preview, finish_open_preview, poll as poll_actions, poll_notices,
};
pub(crate) use attach::attach_path_to_composer;
use search::{is_find_shortcut, open_search};
pub(crate) use tree::{tree, tree_with_overlays};

pub fn toggle(s: &State) -> El {
    let Some(ui) = &s.files else {
        return rune::el();
    };
    if ui.shell_managed {
        return rune::el();
    }
    let drawer = ui.drawer();
    let disabled = ui.stopped || (!drawer.room && !ui.panel);
    let press = screen::action_tx(&s.input_scope, |s, _| {
        if let Some(ui) = &mut s.files {
            if ui.panel || ui.drawer().room {
                ui.show(!ui.panel);
            }
        }
    });
    layout::disclosure_button_tx(
        t(if !drawer.room && !ui.panel {
            "filesPanel.widenWindow"
        } else if ui.panel {
            "instanceShell.filesShell.hideFiles"
        } else {
            "instanceShell.filesShell.showFiles"
        }),
        disabled,
        drawer.pinned,
        press,
    )
    .key("files-toggle")
}

fn document_action_tx(
    s: &State,
    run: impl Fn(&mut super::Ui, &mut rune::Tx) + 'static,
) -> impl Fn(&mut State, &mut rune::Tx) + 'static {
    document_state_action_tx(s, move |s, tx| {
        if let Some(ui) = &mut s.files {
            run(ui, tx);
        }
    })
}

fn document_state_action_tx(
    s: &State,
    run: impl Fn(&mut State, &mut rune::Tx) + 'static,
) -> impl Fn(&mut State, &mut rune::Tx) + 'static {
    let owner = s
        .files
        .as_ref()
        .map(|ui| (ui.document.scope(), ui.detached));
    screen::action_tx(&s.input_scope, move |s, tx| {
        if s.files
            .as_ref()
            .is_some_and(|ui| owner == Some((ui.document.scope(), ui.detached)))
        {
            run(s, tx);
        }
    })
}

#[cfg(target_arch = "wasm32")]
fn refresh_browser_file_wrap(s: &mut State) {
    if let Some(wrap) = crate::platform::storage::browser_file_wrap() {
        s.shell.file_wrap = wrap;
    }
}

fn reader_action(
    s: &State,
    key: &str,
    label: &str,
    disabled: bool,
    run: fn(&mut super::Ui, &mut rune::Tx),
) -> El {
    button::toolbar_button(label, disabled, document_action_tx(s, run)).key(key)
}

fn reader_view_width(ui: &super::Ui) -> Option<f32> {
    if ui.detached {
        return ui.reader_width;
    }
    let drawer = ui.drawer();
    ui.reader_width.or_else(|| {
        ui.host_width.map(|width| {
            if !ui.shell_managed && drawer.pinned {
                width - drawer.width
            } else {
                width
            }
        })
    })
}

#[derive(Clone, Copy)]
pub(crate) struct AttachHooks {
    pub(crate) draft_admissible: fn(&State) -> bool,
    pub(crate) draft_changed: fn(&mut State, &mut rune::Tx),
}

fn toggle_file_wrap(s: &mut State) {
    s.shell.file_wrap = !s.shell.file_wrap;
    #[cfg(target_arch = "wasm32")]
    crate::platform::storage::set_browser_file_wrap(s.shell.file_wrap);
    if let Some(ui) = &mut s.workspace {
        ui.set_file_wrap(s.shell.file_wrap);
    }
}

pub(crate) fn reader(s: &State, attach: AttachHooks) -> El {
    layout::with_source_palette(|| reader::content(s, attach))
}

pub(crate) fn return_to_chat(s: &mut State, tx: &mut rune::Tx) {
    let focus_visible = tx.focus_visible() || tx.by_keys();
    if s.screen.is_launcher() {
        tx.instant();
        if s.no_session_composer_active() {
            tx.focus_when_shown("composer", focus_visible);
        }
    } else {
        let bounds = s.tool_diff_preferences.history_bounds.get();
        s.transcript_display
            .reading_mut()
            .restore_position(s.reader.as_ref(), bounds, tx);
        tx.focus("composer", focus_visible);
    }
}

pub(crate) fn in_shell(s: &State, attach: AttachHooks) -> El {
    let scope = s.input_scope.clone();
    let owner = s
        .files
        .as_ref()
        .map(|ui| (ui.document.scope(), ui.detached));
    reader(s, attach)
        .remaining()
        .on_layout_tx(move |s: &mut State, [_, _, width, _], tx| {
            if s.current_scope(&scope)
                && width.is_finite()
                && width > 0.0
                && let Some(files) = &mut s.files
                && owner == Some((files.document.scope(), files.detached))
            {
                let changed = files.reader_width != Some(width);
                files.reader_width = Some(width);
                #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
                if s.document_window.pending.is_none() {
                    transfer::restore(files, tx);
                }
                if changed {
                    tx.instant();
                }
            }
        })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
