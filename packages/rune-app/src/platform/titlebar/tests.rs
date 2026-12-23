#[cfg(windows)]
use super::items::help_entries;
#[cfg(any(target_os = "windows", target_os = "linux"))]
use super::menubar::COMPACT_MENU_KEY;
use super::*;
#[cfg(windows)]
use crate::{
    platform::updater::{self, CheckResult},
    settings::preferences_requested,
    shell::notifications,
};
use crate::{strings::t, workspace};
use rune_theme_codenomad::shell::TitlebarMenuEntry;

#[test]
fn desktop_menus_construct_localized_items_with_platform_accelerators() {
    use rune_theme_codenomad::catalogue;
    let state = crate::init();
    for (desktop, new_window, reload, redo, fullscreen, maximize) in [
        (
            Desktop::Windows,
            Some("Ctrl+Shift+N"),
            Some("Ctrl+R"),
            "Ctrl+Y",
            "F11",
            "maximize",
        ),
        (Desktop::Mac, Some("⌥⌘N"), Some("⌘R"), "⇧⌘Z", "⌃⌘F", "zoom"),
        (
            Desktop::Linux,
            Some("Ctrl+Alt+N"),
            Some("Ctrl+R"),
            "Ctrl+Y",
            "F11",
            "zoom",
        ),
    ] {
        for language in [
            "en", "de", "es", "fr", "he", "ja", "ne", "ru", "tr", "zh-Hans",
        ] {
            crate::strings::with_locale(language, || {
                for menu in Menu::ALL {
                    assert_ne!(t(menu.key()), menu.key());
                    assert!(!entries(&state, menu, desktop).is_empty());
                }
                for (menu, id, key, chord) in [
                    (
                        Menu::Window,
                        "titlebar-menu-new-window",
                        "newWindow",
                        new_window,
                    ),
                    (Menu::Window, "titlebar-menu-maximize", maximize, None),
                    (Menu::View, "titlebar-menu-reload", "reload", reload),
                    (
                        Menu::View,
                        "titlebar-menu-fullscreen",
                        "fullScreen",
                        Some(fullscreen),
                    ),
                    (Menu::Edit, "titlebar-menu-redo", "redo", Some(redo)),
                ] {
                    let label_key = if desktop == Desktop::Windows && key == "reload" {
                        "rune.refresh".to_owned()
                    } else {
                        format!("window.menu.native.{key}")
                    };
                    let translated = catalogue::message(language, &label_key).unwrap();
                    assert!(
                        entries(&state, menu, desktop).iter().any(|entry| matches!(
                            entry,
                            TitlebarMenuEntry::Item { id: actual, shortcut, label, .. }
                                if *actual == id && shortcut.as_deref() == chord && label == translated
                        )),
                        "{language}: {id}"
                    );
                }
                let (file_id, file_key, file_chord) = if desktop == Desktop::Mac {
                    (
                        "titlebar-menu-close",
                        "window.menu.native.closeWindow",
                        Some("⌥⌘W"),
                    )
                } else {
                    ("titlebar-menu-quit", "window.menu.native.quit", None)
                };
                let file_label = catalogue::message(language, file_key).unwrap();
                assert!(
                    entries(&state, Menu::File, desktop)
                        .iter()
                        .any(|entry| matches!(
                            entry,
                            TitlebarMenuEntry::Item { id, enabled: true, shortcut, label, .. }
                                if *id == file_id
                                    && shortcut.as_deref() == file_chord
                                    && label == file_label
                        )),
                    "{language}: File menu expected {file_id}"
                );
                let quit_completely_label =
                    catalogue::message(language, "window.menu.native.quitCompletely").unwrap();
                assert!(
                    entries(&state, Menu::File, desktop)
                        .iter()
                        .any(|entry| matches!(
                            entry,
                            TitlebarMenuEntry::Item { id, enabled: true, shortcut: None, label, .. }
                                if *id == "titlebar-menu-quit-completely"
                                    && label == quit_completely_label
                        )),
                    "{language}: File menu expected titlebar-menu-quit-completely"
                );
                let (devtools_enabled, devtools_chord) = if desktop == Desktop::Mac {
                    (false, None)
                } else {
                    (true, Some("Ctrl+Alt+I"))
                };
                let devtools_label =
                    catalogue::message(language, "window.menu.native.devTools").unwrap();
                assert!(
                    entries(&state, Menu::View, desktop)
                        .iter()
                        .any(|entry| matches!(
                            entry,
                            TitlebarMenuEntry::Item { id, enabled, shortcut, label, .. }
                                if *id == "titlebar-menu-devtools"
                                    && *enabled == devtools_enabled
                                    && shortcut.as_deref() == devtools_chord
                                    && label == devtools_label
                        )),
                    "{language}: View menu Developer Tools state mismatch"
                );
            });
        }
    }
}

#[cfg(windows)]
fn select(s: &mut State, tx: &mut Tx, key: &str) {
    for item in help_entries(s) {
        if let TitlebarMenuEntry::Item { id, on_select, .. } = item
            && id == key
        {
            on_select(s, tx);
            return;
        }
    }
    panic!("missing Help menu item: {key}");
}

#[cfg(windows)]
#[test]
fn get_updates_reports_progress_without_opening_preferences_and_about_opens_info() {
    let s = crate::init();
    let mut rt = rune::Runtime::new(
        s,
        |_, _| rune::el(),
        (800.0, 600.0),
        rune::Env::new(false, 1.0),
    );
    rt.update(|s, tx| {
        let offer = updater::fixture_offer("2.0.0", updater::resolve_feed(None));
        for (result, message, action) in [
            (
                CheckResult::Available(offer.clone()),
                "releases.desktop.available",
                true,
            ),
            (CheckResult::Busy, "releases.desktop.busy", false),
            (
                CheckResult::Failed("offline".into()),
                "releases.desktop.failed",
                true,
            ),
            (CheckResult::UpToDate, "releases.desktop.current", false),
        ] {
            let check = crate::launcher::fixture_desktop_check(s);
            select(s, tx, "titlebar-menu-get-updates");
            assert_eq!(preferences_requested(s), None);
            assert_eq!(
                notifications::test_update_bubbles(s),
                [(t("releases.desktop.checking"), false)]
            );
            check.try_send((offer.feed, true, result)).unwrap();
            crate::launcher::desktop_updates::poll(s, tx);
            let expected = t(message).replace("{version}", &offer.version);
            assert_eq!(
                notifications::test_update_bubbles(s),
                [(expected.as_str(), action)]
            );
        }

        select(s, tx, "titlebar-menu-about");
        assert_eq!(preferences_requested(s), Some("info"));
    });
}

#[test]
fn view_panel_and_window_new_entries_disable_when_auth_or_modal_blocks_shell() {
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    workspace::opened(&mut s, &project);
    s.show_chat();

    let item_enabled = |state: &State, menu: Menu, target_id: &str| {
        crate::strings::with_locale("en", || {
            entries(state, menu, Desktop::Windows)
                .into_iter()
                .find_map(|entry| match entry {
                    TitlebarMenuEntry::Item { id, enabled, .. } if id == target_id => Some(enabled),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing menu item {target_id}"))
        })
    };

    assert!(item_enabled(&s, Menu::View, "titlebar-menu-left"));
    assert!(item_enabled(&s, Menu::View, "titlebar-menu-right"));
    assert!(item_enabled(&s, Menu::View, "titlebar-menu-timeline"));
    assert!(item_enabled(&s, Menu::Window, "titlebar-menu-new"));

    // Authentication replaces the project view and blocks shell menus.
    s.screen.launcher_mut().unwrap().authentication_required = true;
    assert!(!item_enabled(&s, Menu::View, "titlebar-menu-left"));
    assert!(!item_enabled(&s, Menu::View, "titlebar-menu-right"));
    assert!(!item_enabled(&s, Menu::View, "titlebar-menu-timeline"));
    assert!(!item_enabled(&s, Menu::Window, "titlebar-menu-new"));
    s.screen.launcher_mut().unwrap().authentication_required = false;

    // An open modal disables Window -> New Project alongside Command Palette.
    let mut tx = rune::Tx::default();
    crate::shell::command_palette::open(&mut s, &mut tx);
    assert!(crate::shell::command_palette::is_open(&s));
    assert!(!item_enabled(&s, Menu::Window, "titlebar-menu-new"));
    assert!(!item_enabled(&s, Menu::Window, "titlebar-menu-palette"));
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
#[test]
fn narrow_titlebar_collapses_menus_into_compact_trigger_and_recovers_on_widen() {
    let s = crate::init();
    let mut rt = rune::Runtime::new(
        s,
        |s, cx| crate::strings::with_locale("en", || crate::view(s, cx)),
        (340.0, 600.0),
        rune::Env::new(false, 1.0),
    );
    rt.poll = Some(crate::poll);
    rt.frame(1.0 / 60.0);
    assert!(rt.find(COMPACT_MENU_KEY).is_some());
    assert!(rt.find(Menu::File.key()).is_none());

    rt.click(COMPACT_MENU_KEY);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.find("titlebar-menu-popover").is_some());
    assert!(rt.find(Menu::File.key()).is_some());

    rt.click(Menu::File.key());
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(matches!(
        rt.state.titlebar_menu.open,
        Some(OpenMenu::Menu(Menu::File))
    ));
    assert!(rt.find("titlebar-menu-quit").is_some());

    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.titlebar_menu.open.is_none());
    assert!(rt.find("titlebar-menu-popover").is_none());

    // Widening while the compact menu is open must drop the unanchored popover and dismiss
    // the stale compact menu state on the next poll pass.
    rt.click(COMPACT_MENU_KEY);
    rt.frame(1.0 / 60.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.find("titlebar-menu-popover").is_some());
    rt.set_viewport((800.0, 600.0), 1.0);
    rt.frame(1.0 / 60.0);
    assert!(rt.find(COMPACT_MENU_KEY).is_none());
    assert!(rt.find(Menu::File.key()).is_some());
    assert!(rt.find("titlebar-menu-popover").is_none());
    assert!(!rt.state.titlebar_menu.is_open());
    rt.frame(1.0 / 60.0);
    assert!(rt.state.titlebar_menu.open.is_none());
    assert!(!rt.state.titlebar_menu.is_open());
}

#[test]
fn file_and_help_menu_shortcuts_follow_context_overrides_and_disable() {
    use serde_json::json;

    fn shortcut_of(s: &State, menu: Menu, desktop: Desktop, target: &str) -> Option<String> {
        fn find(list: &[TitlebarMenuEntry<State>], target: &str) -> Option<Option<String>> {
            list.iter().find_map(|entry| match entry {
                TitlebarMenuEntry::Item { id, shortcut, .. } if *id == target => {
                    Some(shortcut.clone())
                }
                TitlebarMenuEntry::Submenu { items, .. } => find(items, target),
                _ => None,
            })
        }
        crate::strings::with_locale("en", || {
            find(&entries(s, menu, desktop), target).expect("menu item")
        })
    }

    // Connected Home: non-Windows File -> Open Folder follows browse-folder; Windows omits it.
    let mut home = crate::init();
    let mut launcher = crate::launcher::Launcher::fixture();
    launcher.connection =
        Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
    home.screen = crate::Screen::Launcher(Box::new(launcher));
    crate::settings::fixture_shortcuts(
        &home,
        json!({
            "browse-folder": [{"key": "f8"}],
            "open-workspace-terminal": [{"key": "f9"}]
        }),
    );
    for (desktop, id, expected) in [
        (Desktop::Linux, "titlebar-menu-open-folder", Some("F8")),
        (Desktop::Windows, "titlebar-menu-open-folder", None),
        (Desktop::Linux, "titlebar-menu-open-terminal", None),
    ] {
        let actual = shortcut_of(&home, Menu::File, desktop, id);
        assert_eq!(actual.as_deref(), expected);
    }
    crate::settings::fixture_shortcuts(&home, json!({ "browse-folder": [] }));
    let folder = "titlebar-menu-open-folder";
    let disabled = shortcut_of(&home, Menu::File, Desktop::Linux, folder);
    assert_eq!(disabled, None);

    // Local project + Help: overrides appear and [] disables them.
    let mut s = crate::init();
    crate::gallery::shell::fixture(&mut s);
    let mut ui = workspace::Ui::new();
    ui.fixture_ready();
    s.workspace = Some(ui);
    let project = s.screen.launcher().unwrap().project.clone().unwrap();
    if let Some(l) = s.screen.launcher_mut() {
        l.connection =
            Some(crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap());
        l.set_fixture_host(crate::platform::LocalHost::fixture(|| {
            crate::platform::ManagedRenewal::Denied
        }));
    }
    workspace::opened(&mut s, &project);
    s.show_chat();
    crate::settings::fixture_shortcuts(
        &s,
        json!({
            "open-workspace-folder": [{"key": "f7"}],
            "open-workspace-terminal": [{"key": "f8"}],
            "open-workspace-editor-vscode": [{"key": "f9"}],
            "open-workspace-editor-cursor": [],
            "open-help": [{"key": "f10"}],
            "open-sponsor": [],
            "open-about": [{"key": "f12"}]
        }),
    );
    for (menu, id, expected) in [
        (Menu::File, "titlebar-menu-open-folder", Some("F7")),
        (Menu::File, "titlebar-menu-open-terminal", Some("F8")),
        (Menu::File, "titlebar-menu-open-in-vscode", Some("F9")),
        (Menu::File, "titlebar-menu-open-in-cursor", None),
        (Menu::Help, "titlebar-menu-help", Some("F10")),
        (Menu::Help, "titlebar-menu-sponsor", None),
        (Menu::Help, "titlebar-menu-about", Some("F12")),
        (Menu::Help, "titlebar-menu-get-updates", None),
    ] {
        let actual = shortcut_of(&s, menu, Desktop::Windows, id);
        assert_eq!(actual.as_deref(), expected);
    }
}
