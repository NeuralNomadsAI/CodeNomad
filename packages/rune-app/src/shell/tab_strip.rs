use crate::{State, breakpoints, strings, workspace};
use rune::El;

pub(crate) fn is_compact(s: &State) -> bool {
    breakpoints::compact_project_tabs(
        s.shell.width(),
        rune_theme_codenomad::layout::touch_sizes(s.shell.touch()),
        s.shell.is_portrait(),
    )
}

fn is_tab_item_key(s: &State, key: &str, tab_key: &str) -> bool {
    key.strip_prefix("t-")
        .or_else(|| key.strip_prefix("c-"))
        .or_else(|| key.strip_prefix("m-"))
        .is_some_and(|id| id == tab_key || workspace::has_tab_key(s, id))
}

pub(crate) fn tab_return_focus(s: &State, candidate: Option<String>, tab_key: &str) -> String {
    if is_compact(s) {
        match candidate {
            Some(key) if !is_tab_item_key(s, &key, tab_key) => key,
            _ => rune_theme_codenomad::tabs::PICKER_TRIGGER.to_owned(),
        }
    } else {
        match candidate {
            Some(key) if key != rune_theme_codenomad::tabs::PICKER_TRIGGER => key,
            _ => format!("t-{tab_key}"),
        }
    }
}

fn close_help_labels(s: &State) -> (String, String) {
    let search_visible = crate::timeline::search::available(s);
    let close_shadowed: &[&str] = if !super::launcher_replaces_project(s)
        && s.screen.launcher().is_some_and(|l| l.project.is_some())
    {
        if search_visible {
            &["session-search", "session-new", "new-instance"]
        } else {
            &["session-new", "new-instance"]
        }
    } else {
        &["new-instance"]
    };
    let new_help = crate::settings::with_shortcut_label_excluding(
        s,
        strings::t("instanceTabs.new.launcherTitle"),
        "new-instance",
        &close_shadowed[..close_shadowed.len() - 1],
    );
    let active_close_help = crate::settings::with_shortcut_label_excluding(
        s,
        strings::t("instanceTab.actions.close.ariaLabel"),
        "close-instance",
        close_shadowed,
    );
    (new_help, active_close_help)
}

fn select_tab(s: &mut State, id: &str, finger: bool, tx: &mut rune::Tx) {
    let pointer_switch =
        !finger && !tx.by_keys() && s.workspace.as_ref().is_some_and(|ui| ui.active_key() != id);
    workspace::select(s, id, tx);
    if pointer_switch && workspace::active_workspace(s).is_some_and(|(key, _)| key == id) {
        focus_project(s, tx);
    }
}

pub(crate) fn strip(s: &State, touch: bool, skip_tab: bool) -> El {
    let Some(projection) = workspace::tab_strip_projection(s) else {
        return rune::el();
    };
    let tabs: Vec<_> = projection
        .tabs
        .iter()
        .map(|tab| rune_theme_codenomad::tabs::ProjectTab {
            id: tab.id.as_str(),
            title: tab.title.as_str(),
            help: tab.help.as_deref(),
            kind: tab.kind,
            status: tab.status,
            // `close` ignores presses while busy; hiding the button for that instant
            // would flicker the whole strip on every session switch.
            closable: tab.closable,
        })
        .collect();
    let actions: Vec<El> = if super::tab_strip_menu::is_collapsed(s) {
        vec![super::tab_strip_menu::trigger(s, touch, skip_tab)]
    } else {
        crate::settings::entries(s, touch, skip_tab)
            .into_iter()
            .chain(std::iter::once(super::notifications::history_entry(
                s, touch, skip_tab,
            )))
            .chain(std::iter::once(super::direct::entry(s, touch, skip_tab)))
            .chain(super::remote_control_entry(s, touch, skip_tab))
            .collect()
    };
    let (new_help, active_close_help) = close_help_labels(s);
    let menu_look = rune_theme_codenomad::layout::popup_menu_look();
    let project_ids: Vec<_> = projection
        .tabs
        .iter()
        .filter(|tab| tab.is_workspace)
        .map(|tab| tab.id.as_str())
        .collect();
    let finger = touch || s.shell.touch();
    if is_compact(s) {
        let scope = s.input_scope.clone();
        let ctx_scope = scope.clone();
        let on_new_scope = scope.clone();
        return rune_theme_codenomad::tabs::compact_bar(rune_theme_codenomad::tabs::CompactBar {
            touch,
            locale: strings::locale(),
            tabs: &tabs,
            active: projection.active_id.as_deref(),
            new_help: &new_help,
            skip_tab,
            open: s.shell.project_picker_open,
            on_new_context: Some(|s: &mut State, tx| {
                s.shell.project_picker_open = false;
                super::new_instance_launcher::open_from_strip(s, tx);
            }),
            on_active_context: Some((
                &project_ids,
                std::rc::Rc::new(move |s, id, point, tx| {
                    if !s.current_scope(&ctx_scope) {
                        return;
                    }
                    s.shell.project_picker_open = false;
                    strings::with_locale(crate::settings::app_locale(s), || {
                        tab_context(s, id, point, menu_look.clone(), tx);
                    });
                }),
            )),
            on_toggle: std::rc::Rc::new(move |s: &mut State, tx| {
                if !s.current_scope(&scope) {
                    return;
                }
                if s.shell.project_picker_open {
                    s.shell.project_picker_open = false;
                } else {
                    super::Panels::dismiss_outside(s, tx);
                    s.shell.project_picker_open = true;
                }
            }),
            on_new: std::rc::Rc::new(move |s: &mut State, tx| {
                if !s.current_scope(&on_new_scope) {
                    return;
                }
                s.shell.project_picker_open = false;
                workspace::new_tab(s, tx);
            }),
            actions,
        });
    }
    let interaction = rune_theme_codenomad::tabs::StripInteraction {
        state: &s.shell.tab_strip,
        state_mut: |s: &mut State| &mut s.shell.tab_strip,
        can_reorder: !workspace::busy(s) && projection.tabs.len() > 1,
        finger,
        can_select: |s: &State| !workspace::busy(s),
        on_move: std::rc::Rc::new(|s: &mut State, tab_id, target_id, after, tx| {
            workspace::move_tab(s, tab_id, target_id, after, tx);
        }),
        on_tab_context: Some((
            &project_ids,
            std::rc::Rc::new(move |s, id, point, tx| {
                strings::with_locale(crate::settings::app_locale(s), || {
                    tab_context(s, id, point, menu_look.clone(), tx);
                });
            }),
        )),
        on_new_context: Some(super::new_instance_launcher::open_from_strip),
    };
    rune_theme_codenomad::tabs::strip_interactive(
        touch,
        strings::locale(),
        &tabs,
        projection.active_id.as_deref(),
        &new_help,
        &active_close_help,
        skip_tab,
        interaction,
        move |s, id, tx| select_tab(s, id, finger, tx),
        workspace::close,
        workspace::new_tab,
        actions,
    )
}

pub(crate) fn overlay(s: &State, overlays: &mut Vec<El>) {
    if !s.shell.project_picker_open || s.workspace.is_none() || !is_compact(s) {
        return;
    }
    let Some(projection) = workspace::tab_strip_projection(s) else {
        return;
    };
    let tabs: Vec<_> = projection
        .tabs
        .iter()
        .map(|tab| rune_theme_codenomad::tabs::ProjectTab {
            id: tab.id.as_str(),
            title: tab.title.as_str(),
            help: tab.help.as_deref(),
            kind: tab.kind,
            status: tab.status,
            closable: tab.closable,
        })
        .collect();
    let project_ids: Vec<_> = projection
        .tabs
        .iter()
        .filter(|tab| tab.is_workspace)
        .map(|tab| tab.id.as_str())
        .collect();
    let (_, active_close_help) = close_help_labels(s);
    let menu_look = rune_theme_codenomad::layout::popup_menu_look();
    let touch = rune_theme_codenomad::layout::touch_sizes(s.shell.touch());
    let finger = touch || s.shell.touch();
    let scope = s.input_scope.clone();
    let select_scope = scope.clone();
    let close_scope = scope.clone();
    let ctx_scope = scope.clone();
    rune_theme_codenomad::tabs::compact_picker_overlay(
        rune_theme_codenomad::tabs::CompactPicker {
            state: &s.shell.tab_strip,
            touch,
            locale: strings::locale(),
            tabs: &tabs,
            active: projection.active_id.as_deref(),
            active_close_help: &active_close_help,
            viewport_width: s.shell.width(),
            context_ids: &project_ids,
            on_tab_context: Some(std::rc::Rc::new(move |s: &mut State, id, point, tx| {
                if !s.current_scope(&ctx_scope) {
                    return;
                }
                s.shell.project_picker_open = false;
                strings::with_locale(crate::settings::app_locale(s), || {
                    tab_context(s, id, point, menu_look.clone(), tx);
                });
            })),
            on_close_picker: std::rc::Rc::new(move |s: &mut State, _| {
                if s.current_scope(&scope) {
                    s.shell.project_picker_open = false;
                }
            }),
            on_select: std::rc::Rc::new(move |s: &mut State, id, tx| {
                if !s.current_scope(&select_scope) {
                    return;
                }
                let same_tab = s.workspace.as_ref().is_some_and(|ui| ui.active_key() == id);
                if workspace::busy(s) && !same_tab {
                    return;
                }
                s.shell.project_picker_open = false;
                select_tab(s, id, finger, tx);
            }),
            on_close: std::rc::Rc::new(move |s: &mut State, id, tx| {
                if !s.current_scope(&close_scope) {
                    return;
                }
                s.shell.project_picker_open = false;
                workspace::close(s, id, tx);
            }),
        },
        overlays,
    );
}

fn focus_project(s: &State, tx: &mut rune::Tx) {
    if super::shortcut_blocked_for_menu(s) || s.shell.has_floating() {
        return;
    }
    if workspace::active_session(s).is_some() {
        if crate::timeline::conversation_shown(s) || s.screen.is_launcher() {
            // Cold restores can mount the conversation on a later frame.
            // Rune cancels this request on the next key or pointer press.
            tx.focus_when_shown("history", false);
        }
    } else if s.shell.visible(0) {
        tx.focus_when_shown("session-list", false);
    } else if s.no_session_composer_active() {
        tx.focus("composer", false);
    }
}

fn tab_context(
    s: &mut State,
    id: &str,
    point: (f32, f32),
    look: rune_theme_codenomad::layout::PopupMenuLook,
    tx: &mut rune::Tx,
) {
    let Some(temporary) = workspace::tab_is_temporary_workspace(s, id) else {
        return;
    };
    if super::shortcut_blocked_for_menu(s) {
        return;
    }
    let rename = strings::t("instanceTab.actions.rename");
    let keep = temporary.then(|| {
        (
            strings::t("instanceTab.actions.keepTemporary"),
            super::temporary::can_keep_tab(s, id),
        )
    });
    let scope = s.input_scope.clone();
    let id = id.to_owned();
    let return_focus = tab_return_focus(s, None, &id);
    rune_theme_codenomad::tabs::project_tab_menu(
        tx,
        point,
        look,
        rename,
        keep,
        move |s: &mut State, picked, tx| {
            if !s.current_scope(&scope) || super::shortcut_blocked_for_menu(s) {
                return;
            }
            strings::with_locale(crate::settings::app_locale(s), || match picked {
                Some("rename") => {
                    super::tab_rename::open_for_tab_with_return_focus(
                        s,
                        &id,
                        Some(return_focus.clone()),
                        tx,
                    );
                }
                Some("keep") => {
                    super::temporary::keep_tab(s, &id, tx);
                }
                _ => {}
            });
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gallery::shell::fixture;
    use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};
    use rune_theme_codenomad::tabs::{PICKER_LIST, PICKER_POPOVER, PICKER_TRIGGER};

    fn english(s: &State, cx: &mut Cx<State>) -> El {
        crate::strings::with_locale("en", || crate::view(s, cx))
    }

    fn settle(rt: &mut Runtime<State>) {
        for _ in 0..8 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt
            .find(key)
            .unwrap_or_else(|| panic!("missing `{key}` in element tree"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    fn two_tab_runtime(touch: bool, size: (f32, f32)) -> Runtime<State> {
        let mut state = crate::init();
        fixture(&mut state);
        state.shell.touch_override = touch;
        let project = state.screen.launcher().unwrap().project.clone().unwrap();
        let mut ui = crate::workspace::Ui::new();
        ui.mark_ready();
        state.workspace = Some(ui);
        crate::workspace::opened(&mut state, &project);
        let mut rt = Runtime::new(state, english, size, Env::new(false, 1.0));
        rt.on_key = Some(crate::shell::keys);
        settle(&mut rt);
        rt.update(|s, tx| crate::workspace::new_tab(s, tx));
        settle(&mut rt);
        assert_eq!(
            workspace::tab_strip_projection(&rt.state)
                .unwrap()
                .tabs
                .len(),
            2
        );
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-1");
        rt
    }

    #[test]
    fn compact_picker_switches_tabs_exposes_context_and_closes_on_phone_and_tablet() {
        for (touch, size) in [
            (true, (390.0, 844.0)),
            (true, (768.0, 1024.0)),
            (false, (639.0, 800.0)),
        ] {
            let mut rt = two_tab_runtime(touch, size);
            assert!(
                rt.find(PICKER_TRIGGER).is_some(),
                "missing picker at {size:?}"
            );
            assert!(rt.find("project-tabs-list").is_none());
            assert!(rt.find("project-tabs-new").is_some());

            click(&mut rt, PICKER_TRIGGER);
            assert!(rt.state.shell.project_picker_open);
            assert!(super::super::shortcuts::overlay_open(&rt.state));
            assert!(super::super::shortcuts::occludes_preview(&rt.state));
            assert!(rt.find(PICKER_POPOVER).is_some());
            assert!(rt.find(PICKER_LIST).is_some());
            assert!(rt.find("m-tab-0").is_some());
            assert!(rt.find("c-tab-0").is_some());

            // Switching to tab-0 closes the picker and updates active tab.
            click(&mut rt, "t-tab-0");
            assert!(!rt.state.shell.project_picker_open);
            assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-0");

            // Reopen and press Escape -> closes and returns focus to trigger.
            click(&mut rt, PICKER_TRIGGER);
            assert!(rt.state.shell.project_picker_open);
            let esc = KeyEvent {
                key: Key::Escape,
                mods: Mods::default(),
            };
            rt.key(esc.clone());
            settle(&mut rt);
            rt.key_up(esc);
            assert!(!rt.state.shell.project_picker_open);
            assert_eq!(rt.presented_focus_key(), Some(PICKER_TRIGGER));

            // Reopen and close tab-0 via sibling close button.
            click(&mut rt, PICKER_TRIGGER);
            click(&mut rt, "c-tab-0");
            assert!(!rt.state.shell.project_picker_open);
            assert_eq!(
                workspace::tab_strip_projection(&rt.state)
                    .unwrap()
                    .tabs
                    .len(),
                1
            );
        }
    }

    #[test]
    fn widening_restores_horizontal_tab_strip_and_closes_compact_picker() {
        let mut rt = two_tab_runtime(false, (639.0, 800.0));
        click(&mut rt, PICKER_TRIGGER);
        assert!(rt.state.shell.project_picker_open);

        rt.set_viewport((1024.0, 768.0), 1.0);
        settle(&mut rt);
        assert!(!rt.state.shell.project_picker_open);
        assert!(rt.find(PICKER_TRIGGER).is_none());
        assert!(rt.find("project-tabs-list").is_some());
    }

    #[test]
    fn compact_picker_guards_busy_switches_and_returns_focus_to_trigger() {
        let mut rt = two_tab_runtime(false, (639.0, 800.0));
        assert_eq!(tab_return_focus(&rt.state, None, "tab-0"), PICKER_TRIGGER);
        assert_eq!(
            tab_return_focus(&rt.state, Some("c-tab-0".into()), "tab-0"),
            PICKER_TRIGGER
        );
        assert_eq!(
            tab_return_focus(&rt.state, Some("t-tab-0".into()), "tab-0"),
            PICKER_TRIGGER
        );
        assert_eq!(
            tab_return_focus(&rt.state, Some("m-tab-0".into()), "tab-0"),
            PICKER_TRIGGER
        );

        // Busy guard blocks switching to another tab from the picker.
        click(&mut rt, PICKER_TRIGGER);
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.pending = true;
                l.authentication_required = true;
            }
        });
        settle(&mut rt);
        click(&mut rt, "t-tab-0");
        assert!(rt.state.shell.project_picker_open);
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-1");
        rt.update(|s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.pending = false;
                l.authentication_required = false;
            }
        });
        settle(&mut rt);
        click(&mut rt, "t-tab-0");
        assert!(!rt.state.shell.project_picker_open);
        assert_eq!(rt.state.workspace.as_ref().unwrap().active_key(), "tab-0");

        // Opening and cancelling rename without explicit return focus restores PICKER_TRIGGER.
        rt.update(|_, tx| {
            strings::with_locale("en", || {
                tx.focus(PICKER_TRIGGER, true);
            });
        });
        settle(&mut rt);
        rt.update(|s, tx| {
            strings::with_locale("en", || {
                assert!(super::super::tab_rename::open_for_tab(s, "tab-0", tx));
            });
        });
        settle(&mut rt);
        assert!(super::super::tab_rename::is_open(&rt.state));
        rt.update(|s, tx| {
            strings::with_locale("en", || super::super::tab_rename::cancel(s, tx));
        });
        settle(&mut rt);
        assert_eq!(rt.presented_focus_key(), Some(PICKER_TRIGGER));

        // F2 while PICKER_TRIGGER is focused opens rename for the active workspace tab.
        let f2 = KeyEvent {
            key: Key::Function(2),
            mods: Mods::default(),
        };
        rt.key(f2.clone());
        settle(&mut rt);
        rt.key_up(f2);
        assert!(super::super::tab_rename::is_open(&rt.state));
        rt.update(|s, tx| {
            strings::with_locale("en", || super::super::tab_rename::cancel(s, tx));
        });
        settle(&mut rt);
        assert_eq!(rt.presented_focus_key(), Some(PICKER_TRIGGER));

        // Wide mode keeps the horizontal tab key fallback (and maps PICKER_TRIGGER back).
        rt.set_viewport((1024.0, 768.0), 1.0);
        settle(&mut rt);
        assert_eq!(tab_return_focus(&rt.state, None, "tab-0"), "t-tab-0");
        assert_eq!(
            tab_return_focus(&rt.state, Some(PICKER_TRIGGER.into()), "tab-0"),
            "t-tab-0"
        );
    }
}
