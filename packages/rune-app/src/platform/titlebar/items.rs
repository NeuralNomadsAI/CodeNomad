use super::{
    EditTarget, Menu,
    accelerators::Action,
    actions::{can_reload_view, close_from_menu, minimize, new_window, reload_view, send_edit_key},
    toggle_full_screen,
};
use crate::{
    State,
    platform::{
        Desktop,
        workspace_open::{Editor, WorkspaceTarget},
    },
    strings::t,
};
use rune::Tx;
use rune_theme_codenomad::shell::{self, TitlebarMenuEntry};
use std::rc::Rc;

fn hotkey_hint(s: &State, action: &str) -> Option<String> {
    let label = (s.titlebar_menu.hooks.menu.shortcut_label)(s, action);
    (!label.is_empty()).then_some(label)
}

fn menu_item(
    id: &'static str,
    label: impl Into<String>,
    enabled: bool,
    checked: Option<bool>,
    shortcut: Option<String>,
    run: impl Fn(&mut State, &mut Tx) + 'static,
) -> TitlebarMenuEntry<State> {
    TitlebarMenuEntry::Item {
        id,
        label: label.into(),
        enabled,
        checked,
        shortcut,
        on_select: Rc::new(move |s: &mut State, tx| {
            let scope = s.titlebar_menu.scope.clone();
            s.titlebar_menu.dismiss();
            if scope
                .as_ref()
                .is_none_or(|captured| s.current_scope(captured))
            {
                crate::strings::with_locale((s.titlebar_menu.hooks.menu.app_locale)(s), || {
                    run(s, tx)
                });
            }
            tx.instant();
        }),
    }
}

pub(super) fn entries(s: &State, menu: Menu, desktop: Desktop) -> Vec<TitlebarMenuEntry<State>> {
    let hint = |action: Action| action.hint(desktop);
    match menu {
        Menu::File => {
            let blocked = (s.titlebar_menu.hooks.shell.shortcut_blocked_for_menu)(s);
            let can_open = (s.titlebar_menu.hooks.shell.can_open_workspace)(s);
            let can_browse = desktop != Desktop::Windows && !blocked;
            let browse_home = can_browse
                && (s.titlebar_menu.hooks.shell.launcher_replaces_project)(s)
                && s.screen
                    .launcher()
                    .is_some_and(|l| l.connection.is_some() && !l.authentication_required);
            let workspace_hint = |action: &str| {
                if can_open && !blocked {
                    hotkey_hint(s, action)
                } else {
                    None
                }
            };
            let open_folder_shortcut = if can_open {
                workspace_hint("open-workspace-folder")
            } else if browse_home {
                hotkey_hint(s, "browse-folder")
            } else {
                None
            };
            let editor_items = Editor::ALL
                .into_iter()
                .map(|editor| {
                    let item_id = match editor {
                        Editor::VsCode => "titlebar-menu-open-in-vscode",
                        Editor::Cursor => "titlebar-menu-open-in-cursor",
                        Editor::Zed => "titlebar-menu-open-in-zed",
                        Editor::VsCodium => "titlebar-menu-open-in-vscodium",
                    };
                    menu_item(
                        item_id,
                        editor.display_name(),
                        can_open,
                        None,
                        workspace_hint(editor.command_id()),
                        move |s, _tx| {
                            (s.titlebar_menu.hooks.shell.open_workspace)(
                                s,
                                WorkspaceTarget::Editor(editor),
                            );
                        },
                    )
                })
                .collect();
            vec![
                menu_item(
                    "titlebar-menu-open-folder",
                    t("window.menu.native.openFolder"),
                    can_open || can_browse,
                    None,
                    open_folder_shortcut,
                    move |s, tx| {
                        if (s.titlebar_menu.hooks.shell.can_open_workspace)(s) {
                            (s.titlebar_menu.hooks.shell.open_workspace)(
                                s,
                                WorkspaceTarget::Folder,
                            );
                        } else if can_browse {
                            let browse = s.titlebar_menu.hooks.launcher.browse;
                            browse(s, tx);
                        }
                    },
                ),
                menu_item(
                    "titlebar-menu-open-terminal",
                    t("window.menu.native.openTerminal"),
                    can_open,
                    None,
                    workspace_hint("open-workspace-terminal"),
                    |s, _tx| {
                        (s.titlebar_menu.hooks.shell.open_workspace)(s, WorkspaceTarget::Terminal);
                    },
                ),
                TitlebarMenuEntry::Submenu {
                    id: "titlebar-menu-open-in",
                    label: t("window.menu.native.openIn").to_owned(),
                    enabled: can_open,
                    open: s.titlebar_menu.open_in_submenu && can_open,
                    on_open: Rc::new(|s: &mut State, open, tx| {
                        if s.titlebar_menu.open_in_submenu != open {
                            s.titlebar_menu.open_in_submenu = open;
                            tx.instant();
                        }
                    }),
                    items: editor_items,
                },
                TitlebarMenuEntry::Separator,
                menu_item(
                    if desktop != Desktop::Mac {
                        "titlebar-menu-quit"
                    } else {
                        "titlebar-menu-close"
                    },
                    t(if desktop != Desktop::Mac {
                        "window.menu.native.quit"
                    } else {
                        "window.menu.native.closeWindow"
                    }),
                    true,
                    None,
                    if desktop == Desktop::Mac {
                        hint(Action::Close)
                    } else {
                        None
                    },
                    move |s, tx| {
                        if desktop != Desktop::Mac {
                            #[cfg(any(windows, target_os = "linux"))]
                            {
                                crate::platform::close_reason::arm(
                                    crate::platform::close_reason::CloseCause::FileQuit,
                                );
                                (s.titlebar_menu.hooks.menu.request_quit)(s, tx);
                            }
                        } else {
                            close_from_menu(s, tx);
                        }
                    },
                ),
                menu_item(
                    "titlebar-menu-quit-completely",
                    t("window.menu.native.quitCompletely"),
                    true,
                    None,
                    None,
                    |s, tx| {
                        crate::platform::close_reason::arm(
                            crate::platform::close_reason::CloseCause::QuitCompletely,
                        );
                        (s.titlebar_menu.hooks.menu.request_quit_completely)(s, tx);
                    },
                ),
            ]
        }
        Menu::Edit => {
            let has_editor = s.titlebar_menu.edit_target.is_some();
            let edit_action = |action: Action, command: &'static str| {
                let target = s.titlebar_menu.edit_target.clone();
                let event = action.edit_key(desktop);
                move |s: &mut State, tx: &mut Tx| match target.clone() {
                    Some(EditTarget::Composer) => {
                        tx.focus("composer", false);
                        (s.titlebar_menu.hooks.apply_composer_edit)(s, command, tx);
                    }
                    Some(EditTarget::Field { anchor, path }) => {
                        if let Some(event) = event.clone() {
                            send_edit_key(s, anchor, path, event, tx);
                        }
                    }
                    None => {}
                }
            };
            vec![
                menu_item(
                    "titlebar-menu-undo",
                    t("window.menu.native.undo"),
                    has_editor,
                    None,
                    hint(Action::Undo),
                    edit_action(Action::Undo, "undo"),
                ),
                menu_item(
                    "titlebar-menu-redo",
                    t("window.menu.native.redo"),
                    has_editor,
                    None,
                    hint(Action::Redo),
                    edit_action(Action::Redo, "redo"),
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-cut",
                    t("window.menu.native.cut"),
                    has_editor,
                    None,
                    hint(Action::Cut),
                    edit_action(Action::Cut, "cut"),
                ),
                menu_item(
                    "titlebar-menu-copy",
                    t("window.menu.native.copy"),
                    has_editor,
                    None,
                    hint(Action::Copy),
                    edit_action(Action::Copy, "copy"),
                ),
                menu_item(
                    "titlebar-menu-paste",
                    t("window.menu.native.paste"),
                    has_editor,
                    None,
                    hint(Action::Paste),
                    edit_action(Action::Paste, "paste"),
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-select-all",
                    t("window.menu.native.selectAll"),
                    has_editor,
                    None,
                    hint(Action::SelectAll),
                    edit_action(Action::SelectAll, "select-all"),
                ),
            ]
        }
        Menu::View => {
            let project = !(s.titlebar_menu.hooks.shell.launcher_replaces_project)(s)
                && s.screen.launcher().is_some_and(|l| l.project.is_some());
            let timeline_enabled = project && !s.screen.is_launcher();
            vec![
                menu_item(
                    "titlebar-menu-left",
                    t("window.menu.leftPanel"),
                    project,
                    Some(s.shell.visible(0)),
                    None,
                    |s, tx| (s.titlebar_menu.hooks.shell.toggle_panel)(s, 0, tx),
                ),
                menu_item(
                    "titlebar-menu-right",
                    t("window.menu.rightPanel"),
                    project,
                    Some(s.shell.visible(1)),
                    None,
                    |s, tx| (s.titlebar_menu.hooks.shell.toggle_panel)(s, 1, tx),
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-timeline",
                    t("window.menu.timeline"),
                    timeline_enabled,
                    Some((s.titlebar_menu.hooks.menu.show_timeline)(s)),
                    None,
                    |s, _tx| {
                        (s.titlebar_menu.hooks.menu.toggle_message_timeline)(s);
                    },
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-reload",
                    t(if desktop == Desktop::Windows {
                        "rune.refresh"
                    } else {
                        "window.menu.native.reload"
                    }),
                    can_reload_view(s),
                    None,
                    hint(Action::Reload),
                    |s, tx| reload_view(s, false, tx),
                ),
                menu_item(
                    "titlebar-menu-force-reload",
                    t(if desktop == Desktop::Windows {
                        "rune.forceRefresh"
                    } else {
                        "window.menu.native.forceReload"
                    }),
                    can_reload_view(s),
                    None,
                    hint(Action::ForceReload),
                    |s, tx| reload_view(s, true, tx),
                ),
                menu_item(
                    "titlebar-menu-devtools",
                    t("window.menu.native.devTools"),
                    desktop != Desktop::Mac,
                    None,
                    hint(Action::DevTools),
                    |s, tx| {
                        #[cfg(any(windows, target_os = "linux"))]
                        super::devtools::toggle(s, tx);
                        #[cfg(not(any(windows, target_os = "linux")))]
                        let _ = (s, tx);
                    },
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-reset-zoom",
                    t("window.menu.native.actualSize"),
                    true,
                    None,
                    hint(Action::ResetZoom),
                    |s, tx| (s.titlebar_menu.hooks.shell.zoom_reset)(s, tx),
                ),
                menu_item(
                    "titlebar-menu-zoom-in",
                    t("window.menu.native.zoomIn"),
                    s.ui_zoom < shell::MAX_UI_ZOOM - 1e-3,
                    None,
                    hint(Action::ZoomIn),
                    |s, tx| (s.titlebar_menu.hooks.shell.zoom_in)(s, tx),
                ),
                menu_item(
                    "titlebar-menu-zoom-out",
                    t("window.menu.native.zoomOut"),
                    s.ui_zoom > shell::MIN_UI_ZOOM + 1e-3,
                    None,
                    hint(Action::ZoomOut),
                    |s, tx| (s.titlebar_menu.hooks.shell.zoom_out)(s, tx),
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-fullscreen",
                    t("window.menu.native.fullScreen"),
                    true,
                    None,
                    hint(Action::FullScreen),
                    |_, tx| toggle_full_screen(tx),
                ),
            ]
        }
        Menu::Window => {
            let blocked = (s.titlebar_menu.hooks.shell.shortcut_blocked_for_menu)(s);
            vec![
                menu_item(
                    "titlebar-menu-new-window",
                    t("window.menu.native.newWindow"),
                    true,
                    None,
                    hint(Action::NewWindow),
                    new_window,
                ),
                menu_item(
                    "titlebar-menu-new",
                    t("commands.newInstance.label"),
                    s.workspace_hooks.can_new_tab(s) && !blocked,
                    None,
                    hotkey_hint(s, "new-instance"),
                    |s, tx| {
                        let hooks = s.workspace_hooks;
                        hooks.new_tab(s, tx);
                    },
                ),
                menu_item(
                    "titlebar-menu-palette",
                    t("commandPalette.title"),
                    !blocked,
                    None,
                    hotkey_hint(s, "open-command-palette"),
                    |s, tx| (s.titlebar_menu.hooks.shell.toggle_command_palette)(s, tx),
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-minimize",
                    t("window.menu.native.minimize"),
                    true,
                    None,
                    hint(Action::Minimize),
                    minimize,
                ),
                menu_item(
                    "titlebar-menu-maximize",
                    t(if desktop == Desktop::Windows {
                        "window.menu.native.maximize"
                    } else {
                        "window.menu.native.zoom"
                    }),
                    true,
                    None,
                    None,
                    |_, tx| tx.toggle_maximized(),
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-window-close",
                    t("window.menu.native.closeWindow"),
                    true,
                    None,
                    hint(Action::Close),
                    close_from_menu,
                ),
            ]
        }
        Menu::Help => help_entries(s),
    }
}

pub(super) fn help_entries(s: &State) -> Vec<TitlebarMenuEntry<State>> {
    let blocked = (s.titlebar_menu.hooks.shell.shortcut_blocked_for_menu)(s);
    let hint = |action: &str| {
        if blocked {
            None
        } else {
            hotkey_hint(s, action)
        }
    };
    vec![
        menu_item(
            "titlebar-menu-help",
            t("window.menu.native.codenomadHelp"),
            true,
            None,
            hint("open-help"),
            |s, tx| (s.titlebar_menu.hooks.shell.open_help_home)(s, tx),
        ),
        menu_item(
            "titlebar-menu-sponsor",
            t("commands.openSponsor.label"),
            true,
            None,
            hint("open-sponsor"),
            |s, tx| (s.titlebar_menu.hooks.shell.open_sponsor_page)(s, tx),
        ),
        menu_item(
            "titlebar-menu-get-updates",
            t("window.menu.native.getUpdates"),
            true,
            None,
            None,
            |s, tx| {
                let check = s.titlebar_menu.hooks.launcher.trigger_desktop_update_check;
                check(s, tx);
            },
        ),
        TitlebarMenuEntry::Separator,
        menu_item(
            "titlebar-menu-about",
            t("commands.openAbout.label"),
            true,
            None,
            hint("open-about"),
            |s, _| (s.titlebar_menu.hooks.menu.open_info)(s),
        ),
    ]
}
