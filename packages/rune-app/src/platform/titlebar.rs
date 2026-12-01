use crate::{State, strings::locale};
#[cfg(target_os = "windows")]
use crate::{
    platform::workspace_open::{Editor, WorkspaceTarget},
    strings::t,
    workspace,
};
use rune::{AppSpec, Cx, El, Tx, row};
use rune_theme_codenomad::shell;
#[cfg(target_os = "windows")]
use rune_theme_codenomad::shell::TitlebarMenuEntry;
#[cfg(target_os = "windows")]
use std::rc::Rc;

#[derive(Default)]
pub(crate) struct MenuState {
    #[cfg(target_os = "windows")]
    open: Option<Menu>,
    #[cfg(target_os = "windows")]
    open_in_submenu: bool,
    #[cfg(target_os = "windows")]
    composer_focused: bool,
    #[cfg(target_os = "windows")]
    scope: Option<Rc<()>>,
}

impl MenuState {
    pub(crate) fn is_open(&self) -> bool {
        #[cfg(target_os = "windows")]
        {
            self.open.is_some()
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }

    pub(crate) fn dismiss(&mut self) -> bool {
        #[cfg(target_os = "windows")]
        {
            let was_open = self.open.take().is_some();
            self.open_in_submenu = false;
            self.composer_focused = false;
            self.scope = None;
            was_open
        }
        #[cfg(not(target_os = "windows"))]
        {
            false
        }
    }
}

pub(crate) fn initial_zoom() -> f32 {
    #[cfg(not(target_arch = "wasm32"))]
    {
        crate::platform::window_placement::saved_zoom()
    }
    #[cfg(target_arch = "wasm32")]
    {
        1.0
    }
}

pub fn available() -> bool {
    cfg!(target_os = "windows")
}

pub(crate) fn toggle_full_screen(tx: &mut Tx) {
    #[cfg(not(target_arch = "wasm32"))]
    if rune_theme_codenomad::automation::refuse_native_activation(
        "Automation cannot activate the window to enter or leave full screen",
    ) {
        return;
    }
    tx.toggle_full_screen();
}

#[cfg(target_os = "windows")]
fn close_from_menu(s: &mut State, tx: &mut Tx) {
    if !rune_theme_codenomad::automation::refuse_native_activation(
        "Automation cannot close the native window from its menu",
    ) && matches!(
        crate::settings::close_request(s, tx),
        shell::CloseResponse::Close
    ) {
        tx.close_window();
    }
}

pub fn run(spec: AppSpec<State>, closing: fn(&mut State, &mut Tx)) {
    #[cfg(any(target_os = "windows", target_arch = "wasm32"))]
    let init = spec.init;
    let app = shell::app(
        spec,
        crate::settings::close_request,
        closing,
        available(),
        locale(),
    );
    #[cfg(not(target_arch = "wasm32"))]
    let app = if let Some(placement) = crate::platform::window_placement::saved_placement() {
        shell::placed_app(app, placement)
    } else {
        app
    };
    #[cfg(not(target_arch = "wasm32"))]
    let app = crate::platform::automation::attach(app).on_open_url(crate::launcher::open_url);
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    let app = app.app_id(crate::platform::notifications_desktop::desktop_id());
    #[cfg(target_os = "windows")]
    let app = {
        let delivery = crate::shell::notifications::native_delivery();
        let handle = app.handle();
        app.init(move || {
            let mut s = init();
            s.notifications.native = delivery;
            s
        })
        .on_ready(move |window| {
            crate::platform::automation::on_ready();
            crate::platform::window_placement::attach(window.clone());
            let window = window.clone();
            handle.update(move |s, _| {
                s.notifications.attach_window(window.clone());
                crate::preview::attach_window(s, window.clone());
                crate::platform::launch::attach(s, window);
            });
        })
    };
    #[cfg(all(not(target_arch = "wasm32"), not(target_os = "windows")))]
    let app = {
        let handle = app.handle();
        app.on_ready(move |window| {
            crate::platform::automation::on_ready();
            #[cfg(not(target_os = "android"))]
            crate::platform::window_placement::attach(window.clone());
            let window = window.clone();
            handle.update(move |s, _| {
                s.notifications.attach_window(window.clone());
                #[cfg(not(target_os = "android"))]
                {
                    crate::preview::attach_window(s, window.clone());
                    crate::platform::launch::attach(s, window);
                }
                #[cfg(target_os = "android")]
                crate::preview::attach_window(s, window);
            });
        })
    };
    #[cfg(target_arch = "wasm32")]
    let app = {
        let handle = app.handle();
        app.init(move || {
            let mut s = init();
            s.notifications.background = Some(handle);
            s
        })
    };
    app.run();
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let locale = locale();
    let rtl = rune_theme_codenomad::catalogue::direction(locale) == "rtl";
    #[cfg(target_os = "windows")]
    if !cfg!(test) && shell::live_caption() && sync_locale(s, locale) {
        // The Win32 frame refreshes the caption geometry at the next platform paint.
        s.native_locale_repaint.set(true);
        (s.wake)();
    }
    let skip_tab = s.shell.has_floating();
    #[cfg(not(target_os = "windows"))]
    let _ = skip_tab;
    shell::titlebar(
        cx,
        crate::platform::desktop_window_title(),
        rtl,
        menus(s, skip_tab),
    )
}

pub(crate) fn overlay(s: &State, layer: &mut Vec<El>) {
    #[cfg(target_os = "windows")]
    build_overlay(s, layer);
    #[cfg(not(target_os = "windows"))]
    let _ = (s, layer);
}

pub fn poll(s: &State) -> bool {
    #[cfg(target_os = "windows")]
    return s.native_locale_repaint.replace(false);
    #[cfg(not(target_os = "windows"))]
    {
        let _ = s;
        false
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn sync_locale(s: &State, locale: &'static str) -> bool {
    if s.native_locale.replace(Some(locale)) == Some(locale) {
        return false;
    }
    shell::native_locale(locale);
    true
}

#[cfg(target_os = "windows")]
const TOP_MENUS: [(&str, Menu); 5] = [
    ("window.menu.file", Menu::File),
    ("window.menu.edit", Menu::Edit),
    ("window.menu.view", Menu::View),
    ("window.menu.window", Menu::Window),
    ("window.menu.help", Menu::Help),
];

#[cfg(target_os = "windows")]
fn open_menu(s: &mut State, menu: Menu, tx: &mut Tx) {
    let composer_focused = tx.focus_within("composer");
    crate::shell::Panels::dismiss_outside(s, tx);
    s.titlebar_menu.open = Some(menu);
    s.titlebar_menu.open_in_submenu = false;
    s.titlebar_menu.composer_focused = composer_focused;
    s.titlebar_menu.scope = Some(s.input_scope.clone());
    tx.focus("titlebar-menu-popover", false);
    tx.instant();
}

#[cfg(target_os = "windows")]
fn menus(s: &State, skip_tab: bool) -> El {
    let active = s.titlebar_menu.open;
    row()
        .role("navigation")
        .label(t("window.menu.ariaLabel"))
        .children(TOP_MENUS.map(|(key, menu)| {
            shell::titlebar_menu_button(
                key,
                t(key),
                active == Some(menu),
                move |s: &mut State, tx| {
                    if s.titlebar_menu.open == Some(menu) {
                        s.titlebar_menu.dismiss();
                        tx.instant();
                    } else {
                        open_menu(s, menu, tx);
                    }
                },
                move |s: &mut State, inside, tx| {
                    if inside
                        && s.titlebar_menu.open.is_some()
                        && s.titlebar_menu.open != Some(menu)
                    {
                        s.titlebar_menu.open = Some(menu);
                        s.titlebar_menu.open_in_submenu = false;
                        tx.instant();
                    }
                },
            )
            .tab_index(if skip_tab { -1 } else { 0 })
        }))
}

#[cfg(target_os = "windows")]
fn reload_view(s: &mut State, force: bool, tx: &mut Tx) {
    if force {
        s.revision = s.revision.wrapping_add(1);
        if let Some(a) = s.agent.as_mut() {
            a.refresh_controls();
        }
    }
    if let Some(id) = workspace::active_session(s).map(str::to_owned) {
        crate::launcher::reload_session(s, id, tx);
    } else if s.commands.is_some() || s.phase == crate::Phase::Failed {
        crate::retry_connection(s, tx);
    } else {
        tx.instant();
    }
}

#[cfg(target_os = "windows")]
fn spawn_new_window() {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe)
            .arg("--new-window")
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
}

#[cfg(target_os = "windows")]
fn hotkey_hint(s: &State, action: &str) -> Option<String> {
    let label = crate::settings::shortcut_label(s, action);
    (!label.is_empty()).then_some(label)
}

#[cfg(target_os = "windows")]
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
                crate::strings::with_locale(crate::settings::app_locale(s), || run(s, tx));
            }
            tx.instant();
        }),
    }
}

#[cfg(target_os = "windows")]
fn build_overlay(s: &State, layer: &mut Vec<El>) {
    let Some(menu) = s.titlebar_menu.open else {
        return;
    };
    let anchor = menu.key();
    let label = t(anchor);
    let entries = match menu {
        Menu::File => {
            let can_open = crate::shell::workspace_open::can_open(s);
            let can_browse = !crate::shell::shortcut_blocked_for_menu(s);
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
                        None,
                        move |s, _tx| {
                            crate::shell::workspace_open::open(s, WorkspaceTarget::Editor(editor));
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
                    None,
                    |s, tx| {
                        if crate::shell::workspace_open::can_open(s) {
                            crate::shell::workspace_open::open(s, WorkspaceTarget::Folder);
                        } else {
                            crate::launcher::browse(s, tx);
                        }
                    },
                ),
                menu_item(
                    "titlebar-menu-open-terminal",
                    t("window.menu.native.openTerminal"),
                    can_open,
                    None,
                    None,
                    |s, _tx| {
                        crate::shell::workspace_open::open(s, WorkspaceTarget::Terminal);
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
                    "titlebar-menu-close",
                    t("window.menu.native.closeWindow"),
                    true,
                    None,
                    None,
                    close_from_menu,
                ),
            ]
        }
        Menu::Edit => {
            let composer_focused = s.titlebar_menu.composer_focused
                && s.composer_active()
                && !s.composer_editing_locked();
            let (undo_len, redo_len) = s.draft.history_len();
            let has_selection = composer_focused && !s.draft.selected().is_empty();
            let has_text = composer_focused && !s.draft.text.is_empty();
            let edit_action = |action: &'static str| {
                move |s: &mut State, tx: &mut Tx| {
                    tx.focus("composer", false);
                    crate::composer::clipboard::apply_edit_action(s, action, tx);
                }
            };
            vec![
                menu_item(
                    "titlebar-menu-undo",
                    t("window.menu.native.undo"),
                    composer_focused && undo_len > 0,
                    None,
                    Some("Ctrl+Z".into()),
                    edit_action("undo"),
                ),
                menu_item(
                    "titlebar-menu-redo",
                    t("window.menu.native.redo"),
                    composer_focused && redo_len > 0,
                    None,
                    Some("Ctrl+Y".into()),
                    edit_action("redo"),
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-cut",
                    t("window.menu.native.cut"),
                    has_selection,
                    None,
                    Some("Ctrl+X".into()),
                    edit_action("cut"),
                ),
                menu_item(
                    "titlebar-menu-copy",
                    t("window.menu.native.copy"),
                    has_selection,
                    None,
                    Some("Ctrl+C".into()),
                    edit_action("copy"),
                ),
                menu_item(
                    "titlebar-menu-paste",
                    t("window.menu.native.paste"),
                    composer_focused,
                    None,
                    Some("Ctrl+V".into()),
                    edit_action("paste"),
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-select-all",
                    t("window.menu.native.selectAll"),
                    has_text,
                    None,
                    Some("Ctrl+A".into()),
                    edit_action("select-all"),
                ),
            ]
        }
        Menu::View => {
            let project = s.screen.launcher().is_some_and(|l| l.project.is_some());
            let timeline_enabled = project && !s.screen.is_launcher();
            vec![
                menu_item(
                    "titlebar-menu-left",
                    t("window.menu.leftPanel"),
                    project,
                    Some(s.shell.visible(0)),
                    None,
                    |s, tx| crate::shell::toggle_panel(s, 0, tx),
                ),
                menu_item(
                    "titlebar-menu-right",
                    t("window.menu.rightPanel"),
                    project,
                    Some(s.shell.visible(1)),
                    None,
                    |s, tx| crate::shell::toggle_panel(s, 1, tx),
                ),
                menu_item(
                    "titlebar-menu-timeline",
                    t("window.menu.timeline"),
                    timeline_enabled,
                    Some(crate::settings::show_timeline(s)),
                    None,
                    |s, _tx| {
                        crate::settings::toggle_message_timeline(s);
                    },
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-reload",
                    t("window.menu.native.reload"),
                    true,
                    None,
                    None,
                    |s, tx| reload_view(s, false, tx),
                ),
                menu_item(
                    "titlebar-menu-force-reload",
                    t("window.menu.native.forceReload"),
                    true,
                    None,
                    None,
                    |s, tx| reload_view(s, true, tx),
                ),
                menu_item(
                    "titlebar-menu-devtools",
                    t("window.menu.native.devTools"),
                    false,
                    None,
                    None,
                    |_, _| {},
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-reset-zoom",
                    t("window.menu.native.actualSize"),
                    true,
                    None,
                    Some("Ctrl+0".into()),
                    crate::shell::zoom_reset,
                ),
                menu_item(
                    "titlebar-menu-zoom-in",
                    t("window.menu.native.zoomIn"),
                    s.ui_zoom < shell::MAX_UI_ZOOM - 1e-3,
                    None,
                    Some("Ctrl++".into()),
                    crate::shell::zoom_in,
                ),
                menu_item(
                    "titlebar-menu-zoom-out",
                    t("window.menu.native.zoomOut"),
                    s.ui_zoom > shell::MIN_UI_ZOOM + 1e-3,
                    None,
                    Some("Ctrl+-".into()),
                    crate::shell::zoom_out,
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-fullscreen",
                    t("window.menu.native.fullScreen"),
                    true,
                    None,
                    Some("F11".into()),
                    |_, tx| toggle_full_screen(tx),
                ),
            ]
        }
        Menu::Window => {
            let blocked = crate::shell::shortcut_blocked_for_menu(s);
            vec![
                menu_item(
                    "titlebar-menu-new-window",
                    t("window.menu.native.newWindow"),
                    true,
                    None,
                    None,
                    |_, _| {
                        if !rune_theme_codenomad::automation::refuse_native_activation(
                            "Automation cannot open a separate native window",
                        ) {
                            spawn_new_window();
                        }
                    },
                ),
                menu_item(
                    "titlebar-menu-new",
                    t("commands.newInstance.label"),
                    workspace::can_new(s),
                    None,
                    hotkey_hint(s, "new-instance"),
                    workspace::new_tab,
                ),
                menu_item(
                    "titlebar-menu-palette",
                    t("commandPalette.title"),
                    !blocked,
                    None,
                    hotkey_hint(s, "open-command-palette"),
                    crate::shell::command_palette::toggle,
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-minimize",
                    t("window.menu.native.minimize"),
                    true,
                    None,
                    None,
                    |_, tx| {
                        if !rune_theme_codenomad::automation::refuse_native_activation(
                            "Automation cannot minimize the native window",
                        ) {
                            tx.minimize();
                        }
                    },
                ),
                menu_item(
                    "titlebar-menu-maximize",
                    t("window.menu.native.maximize"),
                    true,
                    None,
                    None,
                    |_, tx| {
                        if !rune_theme_codenomad::automation::refuse_native_activation(
                            "Automation cannot activate or restore the window to maximize it",
                        ) {
                            tx.toggle_maximized();
                        }
                    },
                ),
                TitlebarMenuEntry::Separator,
                menu_item(
                    "titlebar-menu-window-close",
                    t("window.menu.native.closeWindow"),
                    true,
                    None,
                    None,
                    close_from_menu,
                ),
            ]
        }
        Menu::Help => help_entries(),
    };
    shell::titlebar_menu_popover(
        anchor,
        label,
        entries,
        |s: &mut State, tx| {
            if s.titlebar_menu.dismiss() {
                tx.instant();
            }
        },
        move |s: &mut State, forward, tx| {
            let next = menu.step(forward);
            s.titlebar_menu.open = Some(next);
            s.titlebar_menu.open_in_submenu = false;
            tx.focus("titlebar-menu-popover", true);
            tx.instant();
        },
        layer,
    );
}

#[cfg(target_os = "windows")]
fn help_entries() -> Vec<TitlebarMenuEntry<State>> {
    vec![
        menu_item(
            "titlebar-menu-help",
            t("window.menu.native.codenomadHelp"),
            true,
            None,
            None,
            crate::shell::open_help_home,
        ),
        menu_item(
            "titlebar-menu-sponsor",
            t("commands.openSponsor.label"),
            true,
            None,
            None,
            crate::shell::open_sponsor_page,
        ),
        TitlebarMenuEntry::Separator,
        menu_item(
            "titlebar-menu-get-updates",
            t("window.menu.native.getUpdates"),
            true,
            None,
            None,
            crate::launcher::trigger_desktop_update_check,
        ),
        menu_item(
            "titlebar-menu-about",
            t("commands.openAbout.label"),
            true,
            None,
            None,
            |s, _| crate::settings::open_info(s),
        ),
    ]
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use crate::{
        platform::updater::{self, CheckResult},
        settings::preferences_requested,
        shell::notifications,
    };

    fn select(s: &mut State, tx: &mut Tx, key: &str) {
        for item in help_entries() {
            if let TitlebarMenuEntry::Item { id, on_select, .. } = item
                && id == key
            {
                on_select(s, tx);
                return;
            }
        }
        panic!("missing Help menu item: {key}");
    }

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
}

#[cfg(target_os = "windows")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    File,
    Edit,
    View,
    Window,
    Help,
}

#[cfg(target_os = "windows")]
impl Menu {
    const fn key(self) -> &'static str {
        match self {
            Self::File => "window.menu.file",
            Self::Edit => "window.menu.edit",
            Self::View => "window.menu.view",
            Self::Window => "window.menu.window",
            Self::Help => "window.menu.help",
        }
    }

    const fn step(self, forward: bool) -> Self {
        match (self, forward) {
            (Self::File, true) | (Self::View, false) => Self::Edit,
            (Self::Edit, true) | (Self::Window, false) => Self::View,
            (Self::View, true) | (Self::Help, false) => Self::Window,
            (Self::Window, true) | (Self::File, false) => Self::Help,
            (Self::Help, true) | (Self::Edit, false) => Self::File,
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn menus(_: &State, _: bool) -> El {
    row()
}
