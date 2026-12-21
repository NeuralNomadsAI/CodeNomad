use super::super::{Preferences, responsive::Section};
#[cfg(target_arch = "wasm32")]
use super::close::{can_retry_visibility, retry_visibility_close};
use super::{
    Panel,
    close::{
        acknowledge_save_warning, close, close_or_dismiss_overlay, handle_escape,
        request_close_panel,
    },
    navigation::{apply_web_section, compact_touch, select_web_section},
    pairing_required, sections,
};
use crate::{State, screen, strings::t};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
    settings as chrome,
    window_control::{CloseKind, close_button},
};

fn touch_controls(s: &State, cx: &rune::Cx<State>) -> bool {
    let _ = s;
    #[cfg(test)]
    if s.shell.touch_override {
        return true;
    }
    cx.touch_controls()
}

pub(in crate::settings) fn view(
    s: &State,
    prefs: &Preferences,
    system_more: bool,
    cx: &rune::Cx<State>,
) -> Option<El> {
    let panel = &s.settings.web;
    if !panel.shown || pairing_required(s) {
        return None;
    }
    let touch = touch_controls(s, cx);
    let compact_on_touch = compact_touch(touch);
    let width = panel.narrow.effective_width(s.window_size[0]);
    let narrow = compact_on_touch || chrome::is_narrow(width);
    let sections: Vec<_> = Section::ORDER
        .into_iter()
        .filter(|section| match section {
            Section::OpenCode | Section::Remote | Section::Servers => {
                panel.can_open_section(prefs, *section)
            }
            Section::ConfigFiles => panel.can_open_section(prefs, Section::ConfigFiles),
            Section::Stats => super::super::stats::supported(prefs),
            _ => true,
        })
        .collect();
    let mut layers = Vec::new();
    let stacked = chrome::is_stacked(width);
    let body = chrome::with_stacked(stacked, || {
        sections::body(s, prefs, system_more, cx, width, touch, &mut layers)
    });
    let body = home_auth_banner(prefs, body);
    push_dialogs(panel, prefs, &mut layers);
    let root = if narrow {
        let on_close = screen::action(&s.input_scope, close);
        let nav_items: Vec<_> = sections
            .iter()
            .map(|&section| (section.nav_key(), section.label(), panel.section == section))
            .collect();
        let bar = chrome::compact_bar_in(
            t("settings.navigationAriaLabel"),
            panel.section.nav_key(),
            panel.section.label(),
            panel.narrow.picker_open(),
            nav_items,
            t("settings.close"),
            touch,
            Some("embedded-preferences"),
            &mut layers,
            move |s: &mut State, tx| {
                s.settings.web.narrow.seed_touch(compact_on_touch);
                s.settings.web.narrow.toggle_picker(tx);
            },
            |s: &mut State, tx| {
                s.settings.web.narrow.close_picker_focus(tx);
            },
            |s: &mut State, key, tx| {
                if let Some(section) = Section::from_nav_key(key) {
                    select_web_section(s, section, Some(tx));
                }
            },
            move |s: &mut State, _| on_close(s),
        );
        chrome::embedded_narrow_frame(
            t("settings.title"),
            chrome::narrow_pane(panel.section.pane_key(), bar, [body]),
            layers,
            handle_escape,
        )
    } else {
        let labels: Vec<_> = sections.iter().map(|section| section.label()).collect();
        let navigation = chrome::segments(
            t("settings.navigationAriaLabel"),
            &labels,
            sections
                .iter()
                .position(|section| *section == panel.section),
            false,
            move |s: &mut State, index| {
                if let Some(&section) = sections.get(index) {
                    select_web_section(s, section, None);
                }
            },
        );
        chrome::embedded_section(
            t("settings.title"),
            col()
                .full_width()
                .separate(Space::Md)
                .child(navigation)
                .child(body),
            close_button(
                CloseKind::Window,
                t("settings.close"),
                screen::action_tx(&s.input_scope, |s, _| close(s)),
            )
            .key("close-preferences"),
            close_or_dismiss_overlay,
        )
        .children(layers)
    }
    .on_key_preview(|s: &mut State, event, tx| {
        event.key == rune::Key::Escape
            && event.mods == rune::Mods::default()
            && !tx.key_repeat()
            && !tx.focus_within("opencode-logs-window")
            && !s.settings.web.narrow.picker_open()
            && s.settings.web.section == Section::OpenCode
            && s.settings.web.opencode.dismiss_logs()
    })
    .on_layout_tx(move |s: &mut State, [_, _, width, _], tx| {
        s.settings
            .web
            .narrow
            .measure_with_touch(width, compact_on_touch, tx);
    });
    Some(root)
}

fn home_auth_banner(prefs: &Preferences, body: El) -> El {
    if !prefs.can_reopen_home_auth() {
        return body;
    }
    let mut notice =
        col()
            .full_width()
            .separate(Space::Xs)
            .child(rune_theme_codenomad::feedback::inline_error(t(
                "authRecovery.title",
            )));
    if let Some(origin) = prefs.backend.as_ref().map(|b| b.base.trim_end_matches('/'))
        && !origin.is_empty()
    {
        notice = notice.child(text(origin).wrap().key("settings-reopen-home-origin"));
    }
    col()
        .full_width()
        .separate(Space::Sm)
        .child(
            layout::action_row().child(notice).child(
                layout::button(t("authRecovery.signIn"), false, |s: &mut State| {
                    s.settings.shared.borrow_mut().request_home_auth_reopen();
                })
                .key("settings-reopen-home-auth"),
            ),
        )
        .child(body)
}

fn push_dialogs(panel: &Panel, prefs: &Preferences, layers: &mut Vec<El>) {
    if let Some(editor) = prefs.memory.editor_view(
        &panel.memory_editor,
        |s: &mut State| &mut s.settings.web.memory_editor,
        |s: &mut State, action| {
            super::super::memory::review_action(&mut s.settings.shared.borrow_mut(), action)
        },
    ) {
        layers.push(editor);
    }
    let palette_dirty = panel.general.dirty() && !panel.general.busy(prefs);
    if panel.is_closing() {
        #[cfg(not(target_arch = "wasm32"))]
        let waiting = layout::waiting_dialog("settings-closing-drain", t("settings.title"));
        #[cfg(target_arch = "wasm32")]
        let waiting = layout::dialog(
            "settings-closing-drain",
            t("settings.title"),
            t("alertDialog.actions.cancel"),
            |s: &mut State| {
                s.settings.web.closing_visibility = false;
                s.settings.web.save_warning = true;
            },
        )
        .click_outside(false);
        layout::mount_dialog(
            waiting.open(true).child(
                col().full_width().pad(Space::Md).child(
                    rune_theme_codenomad::loading::status(t("rune.loading"))
                        .key("settings-closing-drain-status"),
                ),
            ),
            layers,
        );
    } else if panel.confirm_config_close {
        layers.push(super::super::config_files::confirm_discard(
            |s: &mut State, accept, _| {
                s.settings.web.confirm_config_close = false;
                let mut prefs = s.settings.shared.borrow_mut();
                if accept {
                    s.settings.web.config_files.discard_draft();
                    request_close_panel(&mut s.settings.web, &mut prefs);
                } else {
                    s.settings.web.sync_general_memory(&mut prefs);
                }
            },
        ));
    } else if panel.confirm_palette_close && palette_dirty {
        layers.push(super::super::config_files::confirm_discard(
            |s: &mut State, accept, _| {
                s.settings.web.confirm_palette_close = false;
                let mut prefs = s.settings.shared.borrow_mut();
                if accept {
                    s.settings.web.general.discard_draft(&mut prefs);
                    request_close_panel(&mut s.settings.web, &mut prefs);
                } else {
                    s.settings.web.sync_general_memory(&mut prefs);
                }
            },
        ));
    } else if panel.confirm_memory_close && panel.memory_editor.has_unsaved() {
        layers.push(super::super::config_files::confirm_discard(
            |s: &mut State, accept, _| {
                s.settings.web.confirm_memory_close = false;
                let mut prefs = s.settings.shared.borrow_mut();
                if accept {
                    s.settings.web.memory_editor.close();
                    request_close_panel(&mut s.settings.web, &mut prefs);
                } else {
                    s.settings.web.sync_general_memory(&mut prefs);
                }
            },
        ));
    } else if panel.save_warning {
        layout::mount_dialog(
            layout::dialog(
                "settings-save-warning",
                t("settings.title"),
                t("settings.close"),
                acknowledge_save_warning,
            )
            .open(true)
            .click_outside(false)
            .child(
                col()
                    .full_width()
                    .pad(Space::Md)
                    .separate(Space::Md)
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "settings.preferenceSaveFailed",
                    )))
                    .child(rune_theme_codenomad::button::modal_footer([
                        #[cfg(target_arch = "wasm32")]
                        layout::button(
                            t("settings.memory.discardConfirm"),
                            false,
                            acknowledge_save_warning,
                        )
                        .key("settings-save-warning-discard"),
                        #[cfg(target_arch = "wasm32")]
                        layout::primary_button(
                            t("sessionList.loadError.retry"),
                            !can_retry_visibility(prefs),
                            retry_visibility_close,
                        )
                        .key("settings-save-warning-retry")
                        .autofocus(),
                        #[cfg(not(target_arch = "wasm32"))]
                        layout::primary_button(
                            t("alertDialog.actions.ok"),
                            false,
                            acknowledge_save_warning,
                        )
                        .key("settings-save-warning-ok")
                        .autofocus(),
                    ])),
            ),
            layers,
        );
    } else if let Some(next_section) = panel
        .pending_section
        .filter(|&next| palette_dirty && panel.can_open_section(prefs, next))
    {
        layers.push(super::super::config_files::confirm_discard(
            move |s: &mut State, accept, tx| {
                s.settings.web.pending_section = None;
                if accept && !s.settings.web.config_files.busy() {
                    let mut prefs = s.settings.shared.borrow_mut();
                    if !s.settings.web.general.busy(&prefs)
                        && s.settings.web.can_open_section(&prefs, next_section)
                    {
                        s.settings.web.general.discard_draft(&mut prefs);
                        apply_web_section(&mut s.settings.web, &mut prefs, next_section);
                        drop(prefs);
                        s.settings.web.narrow.close_picker_focus(tx);
                        return;
                    }
                }
                let mut prefs = s.settings.shared.borrow_mut();
                s.settings.web.sync_general_memory(&mut prefs);
            },
        ));
    }
}
