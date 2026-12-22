#[cfg(target_os = "windows")]
use super::Preferences;
use super::{
    CloseConfirm, Cx, El, Layout, Owner, Section, Window, chrome, col, layout, render_with,
    sections, t,
};
use rune::text;

#[cfg(target_os = "windows")]
fn with_native_caption(frame: El, cx: &mut Cx<Window>, prefs: &Preferences) -> El {
    let locale = prefs.locale().unwrap_or_else(crate::strings::locale);
    match chrome::caption::bar(
        cx,
        locale,
        t("settings.title"),
        [
            t("window.controls.minimize"),
            t("window.controls.maximize"),
            t("window.controls.close"),
        ],
        Window::request_close,
    ) {
        Some(caption) => chrome::with_caption(caption, frame),
        None => frame,
    }
}

pub(in crate::settings) fn view(s: &Window, cx: &mut Cx<Window>) -> El {
    s.general.commit_palette(&s.shared, cx.system_dark());
    let prefs = s.shared.borrow();
    rune_theme_codenomad::shell::apply_zoom(cx, prefs.ui_zoom());
    s.sync_close_guard(&prefs);
    let system_dark = cx.system_dark();
    let system_more = cx.system_increased_contrast();
    if prefs.awaiting_appearance() {
        let frame = rune::el().key("preferences-bootstrap");
        #[cfg(target_os = "windows")]
        let frame = render_with(cx, &prefs, system_more, false, |cx| {
            with_native_caption(frame, cx, &prefs)
        });
        return frame;
    }
    s.general
        .close_palette_on_slot_change(prefs.dark(system_dark));
    render_with(cx, &prefs, system_more, true, |cx| {
        let section = s.section.label();
        let touch = layout::resolve_touch_controls(cx.touch_controls());
        let narrow = s.is_narrow();
        let nav_items: Vec<_> = Section::ORDER
            .into_iter()
            .filter(|&item| match item {
                Section::Servers => s.can_open_section(&prefs, Section::Servers),
                Section::Stats => super::super::stats::supported(&prefs),
                Section::ConfigFiles => s.can_open_section(&prefs, Section::ConfigFiles),
                _ => true,
            })
            .map(|item| (item.nav_key(), item.label(), s.section == item))
            .collect();
        let mut layers = Vec::new();
        let initial_connecting = s.is_initial_connecting(&prefs);
        let (key, status, controls) = {
            let status = if initial_connecting {
                rune_theme_codenomad::loading::status(t("rune.loading"))
            } else if prefs.can_reopen_home_auth() {
                let mut notice = col()
                    .full_width()
                    .separate(rune_theme_codenomad::Space::Xs)
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "authRecovery.title",
                    )));
                if let Some(origin) = prefs.backend.as_ref().map(|b| b.base.trim_end_matches('/'))
                    && !origin.is_empty()
                {
                    notice = notice.child(text(origin).wrap().key("settings-reopen-home-origin"));
                }
                layout::action_row().child(notice).child(
                    layout::button(t("authRecovery.signIn"), false, |s: &mut Window| {
                        s.shared.borrow_mut().request_home_auth_reopen();
                    })
                    .key("settings-reopen-home-auth"),
                )
            } else if let Some(error) = match s.section {
                Section::General => prefs.general_error(),
                Section::Conversation => prefs.transcript_error(),
                _ => None,
            }
            .or_else(|| {
                (prefs.backend.is_none() && prefs.saved(Owner::Config).is_none())
                    .then_some("rune.connect_error")
            }) {
                layout::action_row()
                    .child(rune_theme_codenomad::feedback::inline_error(t(error)))
                    .child(layout::button(
                        t("sessionList.loadError.retry"),
                        !prefs.can_retry(),
                        |s: &mut Window| match s.section {
                            Section::Conversation => s.shared.borrow_mut().retry_transcript(),
                            _ => s.shared.borrow_mut().retry_general(),
                        },
                    ))
            } else if prefs.saved(Owner::Config).is_none() {
                rune_theme_codenomad::loading::status(t("rune.loading"))
            } else {
                rune::el()
            };
            let stacked = chrome::is_stacked(s.narrow.width());
            let (key, controls) = chrome::with_stacked(stacked, || {
                sections::content(
                    s,
                    cx,
                    &prefs,
                    system_dark,
                    system_more,
                    touch,
                    initial_connecting,
                    &mut layers,
                )
            });
            (key, status, controls)
        };
        if let Some(editor) = prefs.memory.editor_view(
            &s.memory_editor,
            |s: &mut Window| &mut *s.memory_editor,
            |s: &mut Window, action| {
                super::super::memory::review_action(&mut s.shared.borrow_mut(), action)
            },
        ) {
            layers.push(editor);
        }
        let palette_saving = s.general.busy(&prefs);
        let active_confirm_close = match s.confirm_close {
            Some(CloseConfirm::ConfigFiles) if s.config_files.dirty() => {
                Some(CloseConfirm::ConfigFiles)
            }
            Some(CloseConfirm::Palette) if s.general.dirty() && !palette_saving => {
                Some(CloseConfirm::Palette)
            }
            Some(CloseConfirm::Memory)
                if s.memory_editor.has_unsaved() && !s.memory_editor.busy() =>
            {
                Some(CloseConfirm::Memory)
            }
            _ => None,
        };
        if active_confirm_close == Some(CloseConfirm::ConfigFiles) {
            layers.push(super::super::config_files::confirm_discard(
                |s: &mut Window, accept, tx| {
                    s.confirm_close = None;
                    if accept {
                        s.config_files.discard_draft();
                        s.request_close(tx);
                    } else {
                        s.cancel_close_main();
                        s.sync_general_memory();
                    }
                },
            ));
        } else if active_confirm_close == Some(CloseConfirm::Palette) {
            layers.push(super::super::config_files::confirm_discard(
                |s: &mut Window, accept, tx| {
                    s.confirm_close = None;
                    if accept {
                        let mut prefs = s.shared.borrow_mut();
                        s.general.discard_draft(&mut prefs);
                        drop(prefs);
                        s.request_close(tx);
                    } else {
                        s.cancel_close_main();
                        s.sync_general_memory();
                    }
                },
            ));
        } else if active_confirm_close == Some(CloseConfirm::Memory) {
            layers.push(layout::confirmation_danger(
                t("settings.memory.discard"),
                t("settings.memory.cancel"),
                t("settings.memory.discardConfirm"),
                |s: &mut Window, accept, tx| {
                    s.confirm_close = None;
                    if accept {
                        s.memory_editor = Default::default();
                        s.request_close(tx);
                    } else {
                        s.cancel_close_main();
                        s.sync_general_memory();
                    }
                },
            ));
        } else if let Some(next_section) = s.pending_section.filter(|&next| {
            s.general.dirty() && !palette_saving && s.can_open_section(&prefs, next)
        }) {
            layers.push(super::super::config_files::confirm_discard(
                move |s: &mut Window, accept, _tx| {
                    s.pending_section = None;
                    if accept && !s.config_files.busy() {
                        let mut prefs = s.shared.borrow_mut();
                        if !s.general.busy(&prefs) && s.can_open_section(&prefs, next_section) {
                            s.general.discard_draft(&mut prefs);
                            drop(prefs);
                            s.switch_section(next_section);
                            return;
                        }
                    }
                    s.sync_general_memory();
                },
            ));
        }
        let frame = if narrow {
            let bar = chrome::compact_bar(
                t("settings.navigationAriaLabel"),
                s.section.nav_key(),
                section,
                s.narrow.picker_open(),
                nav_items,
                t("settings.close"),
                touch,
                &mut layers,
                |s: &mut Window, tx| s.narrow.toggle_picker(tx),
                |s: &mut Window, tx| {
                    s.narrow.close_picker_focus(tx);
                },
                |s: &mut Window, key, tx| s.select_nav_section(key, Some(tx)),
                Window::request_close,
            );
            chrome::narrow_frame(chrome::narrow_pane(key, bar, [status, controls]), layers)
        } else {
            let nav = chrome::nav(
                t("settings.title"),
                t("settings.navigationAriaLabel"),
                nav_items,
                |s: &mut Window, key| s.select_nav_section(key, None),
            );
            let pane = chrome::pane(key, section, [status, controls]);
            chrome::frame(nav, pane, layers)
        }
        .key("preferences-frame")
        .on_layout_tx(|s: &mut Window, [_, _, width, _], tx| s.measure_viewport(width, tx));
        #[cfg(target_os = "windows")]
        let frame = with_native_caption(frame, cx, &prefs);
        // On Android this window is a page of the phone's one window: clear of its bars and
        // keyboard, as the shell is.
        #[cfg(mobile)]
        let frame = layout::safe_area(cx, frame);
        frame.on_window_focus(|s: &mut Window, focused, _| {
            if !focused {
                s.recording_shortcut = false;
            } else {
                codenomad_client::stream::probe_stale();
                if s.section == Section::OpenCode {
                    s.check_opencode(Some(false));
                } else if s.section == Section::General {
                    s.shared.borrow_mut().memory.invalidate();
                }
            }
        })
    })
}
