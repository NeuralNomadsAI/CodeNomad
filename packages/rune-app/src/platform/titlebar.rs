use crate::{State, platform::Desktop, strings::locale};
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use crate::{
    platform::workspace_open::{Editor, WorkspaceTarget},
    strings::t,
    workspace,
};
use rune::{AppSpec, Cx, El, Tx, row};
use rune_theme_codenomad::shell;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use rune_theme_codenomad::shell::TitlebarMenuEntry;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use std::rc::Rc;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod accelerators;
#[cfg(any(windows, target_os = "linux"))]
mod devtools;
#[cfg(target_os = "macos")]
mod native_macos;

#[derive(Default)]
pub(crate) struct MenuState {
    #[cfg(any(windows, target_os = "linux"))]
    devtools: Option<devtools::Window>,
    #[cfg(target_os = "macos")]
    native: native_macos::NativeMenus,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    native_locale: std::cell::Cell<Option<&'static str>>,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    native_locale_repaint: std::cell::Cell<bool>,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    open: Option<OpenMenu>,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    compact: std::cell::Cell<bool>,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    open_in_submenu: bool,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    edit_target: Option<EditTarget>,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    scope: Option<Rc<()>>,
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[derive(Clone)]
enum EditTarget {
    Composer,
    Field { anchor: String, path: String },
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
impl EditTarget {
    fn anchor(&self) -> &str {
        match self {
            Self::Composer => "composer",
            Self::Field { anchor, .. } => anchor,
        }
    }
}

impl MenuState {
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) fn close_devtools(&mut self) {
        if let Some((window, _)) = self.devtools.take() {
            window.close();
        }
    }

    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    fn native_attached(&self) -> bool {
        #[cfg(target_os = "macos")]
        return self.native.attached();
        #[cfg(not(target_os = "macos"))]
        false
    }

    pub(crate) fn is_open(&self) -> bool {
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        {
            match self.open {
                None => false,
                Some(OpenMenu::Compact) => self.compact.get(),
                Some(OpenMenu::Menu(_)) => true,
            }
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        {
            false
        }
    }

    pub(crate) fn dismiss(&mut self) -> bool {
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        {
            let was_open = self.is_open();
            self.open = None;
            self.open_in_submenu = false;
            self.edit_target = None;
            self.scope = None;
            was_open
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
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
    Desktop::CURRENT.is_some()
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

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn close_window_with_cause(s: &mut State, tx: &mut Tx, cause: super::close_reason::CloseCause) {
    if !rune_theme_codenomad::automation::refuse_native_activation(
        "Automation cannot close the native window from its menu",
    ) {
        super::close_reason::arm(cause);
        if matches!(
            crate::settings::close_request(s, tx),
            shell::CloseResponse::Close
        ) {
            tx.close_window();
        }
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn close_from_menu(s: &mut State, tx: &mut Tx) {
    close_window_with_cause(s, tx, super::close_reason::CloseCause::MenuClose);
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn close_from_accelerator(s: &mut State, tx: &mut Tx) {
    close_window_with_cause(s, tx, super::close_reason::CloseCause::AcceleratorClose);
}

fn native_close_request(s: &mut State, tx: &mut Tx) -> shell::CloseResponse {
    #[cfg(not(target_arch = "wasm32"))]
    super::close_reason::arm(super::close_reason::CloseCause::CloseRequested {
        focused: super::close_reason::is_focused(),
    });
    crate::settings::close_request(s, tx)
}

pub fn run(spec: AppSpec<State>, closing: fn(&mut State, &mut Tx)) {
    #[cfg(any(target_os = "windows", target_arch = "wasm32"))]
    let init = spec.init;
    let app = shell::app(spec, native_close_request, closing, available(), locale());
    #[cfg(not(target_arch = "wasm32"))]
    let app = if let Some(placement) = crate::platform::window_placement::saved_placement() {
        shell::placed_app(app, placement)
    } else {
        app
    };
    #[cfg(not(target_arch = "wasm32"))]
    let app = crate::platform::automation::attach(app)
        .on_open_url(crate::launcher::open_url)
        .on_popup_menu(crate::shell::render::open_popup_fallback);
    #[cfg(windows)]
    let app = app.on_window_event(|s, event, tx| {
        crate::settings::shortcuts::dead_key_shortcut(Some(s), event, tx)
    });
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    let app = if super::window_restore::open_inactive() {
        app.open_inactive()
    } else {
        app
    };
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    let app = if super::window_restore::profile_directory().is_some() {
        app.on_placement(|_, placement, _| {
            super::window_placement::observe(shell::captured_window_placement(placement));
            false
        })
    } else {
        app
    };
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    {
        let handle = app.handle();
        let updates = handle.clone();
        super::window_restore::watch(
            move || {
                super::close_reason::arm(super::close_reason::CloseCause::ProfileQuit);
                handle.quit();
            },
            move |policy| {
                updates.update(move |s, _| {
                    super::window_placement::profile_policy_changed(&policy.generation);
                    crate::workspace::profile_policy_changed(s, policy);
                });
            },
        );
    }
    #[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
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
            super::window_restore::ready(window);
            let window = window.clone();
            handle.update(move |s, _| {
                crate::settings::register_opener(s, window.clone());
                s.notifications.attach_window(window.clone());
                crate::preview::attach_window(s, window.clone());
                crate::platform::launch::attach(s, window);
            });
        })
    };
    #[cfg(all(not(target_arch = "wasm32"), not(target_os = "windows")))]
    let app = {
        let handle = app.handle();
        #[cfg(target_os = "macos")]
        let menus = app.handle();
        app.on_ready(move |window| {
            #[cfg(target_os = "macos")]
            let bar = shell::MenuBar::new(menus.clone());
            crate::platform::automation::on_ready();
            #[cfg(not(mobile))]
            {
                crate::platform::window_placement::attach(window.clone());
                super::window_restore::ready(window);
            }
            let window = window.clone();
            handle.update(move |s, _| {
                #[cfg(target_os = "macos")]
                native_macos::attach(s, bar);
                #[cfg(not(mobile))]
                crate::settings::register_opener(s, window.clone());
                s.notifications.attach_window(window.clone());
                #[cfg(not(mobile))]
                {
                    crate::preview::attach_window(s, window.clone());
                    crate::platform::launch::attach(s, window);
                }
                #[cfg(mobile)]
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
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    if !cfg!(test) && !shell::is_headless() && sync_locale(&s.titlebar_menu, locale) {
        // Native caption geometry follows the updated direction at the next platform paint.
        s.titlebar_menu.native_locale_repaint.set(true);
        (s.wake)();
    }
    let skip_tab = s.shell.has_floating();
    let compact = shell::titlebar_compact_menus(cx);
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        s.titlebar_menu.compact.set(compact);
        if !compact && matches!(s.titlebar_menu.open, Some(OpenMenu::Compact)) {
            (s.wake)();
        }
    }
    shell::titlebar(
        cx,
        crate::platform::desktop_window_title(),
        rtl,
        menus(s, compact, skip_tab),
    )
}

pub(crate) fn overlay(s: &State, layer: &mut Vec<El>) {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    if let Some(desktop) = Desktop::CURRENT {
        build_overlay(s, desktop, layer);
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    let _ = (s, layer);
}

pub fn poll(s: &mut State) -> bool {
    #[cfg(target_os = "macos")]
    let moved = native_macos::sync(s);
    #[cfg(not(target_os = "macos"))]
    let moved = false;
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    {
        let dismissed = if !s.titlebar_menu.compact.get()
            && matches!(s.titlebar_menu.open, Some(OpenMenu::Compact))
        {
            s.titlebar_menu.dismiss()
        } else {
            false
        };
        s.titlebar_menu.native_locale_repaint.replace(false) | moved | dismissed
    }
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = (s, moved);
        false
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn sync_locale(menu: &MenuState, locale: &'static str) -> bool {
    if menu.native_locale.replace(Some(locale)) == Some(locale) {
        return false;
    }
    shell::native_locale(locale);
    true
}

#[cfg(all(test, feature = "test-support", target_os = "windows"))]
pub(crate) fn sync_locale_for_test(state: &State, locale: &'static str) -> bool {
    sync_locale(&state.titlebar_menu, locale)
}

#[cfg(all(test, feature = "test-support", target_os = "windows"))]
pub(crate) fn native_locale_for_test(state: &State) -> Option<&'static str> {
    state.titlebar_menu.native_locale.get()
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
const COMPACT_MENU_KEY: &str = "window.menu.compact";

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn open_menu(s: &mut State, menu: OpenMenu, tx: &mut Tx) {
    let composer =
        tx.focus_within("composer") && s.composer_active() && !s.composer_editing_locked();
    s.titlebar_menu.open = Some(menu);
    s.titlebar_menu.open_in_submenu = false;
    s.titlebar_menu.scope = Some(s.input_scope.clone());
    tx.read_elements(move |s: &mut State, elements, tx| {
        if s.titlebar_menu.is_open() {
            s.titlebar_menu.edit_target = if composer {
                Some(EditTarget::Composer)
            } else {
                shell::focused_titlebar_editor(elements)
                    .map(|(anchor, path)| EditTarget::Field { anchor, path })
            };
            tx.focus_when_shown("titlebar-menu-popover", false);
        }
    });
    tx.instant();
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn send_edit_key(s: &mut State, anchor: String, path: String, key: rune::KeyEvent, tx: &mut Tx) {
    let scope = s.input_scope.clone();
    tx.focus(anchor, false);
    tx.read_elements(move |_: &mut State, _, tx| {
        // The menu's focus return and the editor's focus must settle before routing the key.
        tx.read_elements(move |s: &mut State, elements, tx| {
            if s.current_scope(&scope) && elements.iter().any(|el| el.path == path && el.focused) {
                tx.send_key(key);
            }
        });
    });
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn menus(s: &State, compact: bool, skip_tab: bool) -> El {
    // The menu bar holds them on macOS.
    if cfg!(target_os = "macos") && s.titlebar_menu.native_attached() {
        return row();
    }
    let active = s.titlebar_menu.open;
    let label = t("window.menu.ariaLabel");
    let region = row().role("navigation").label(label);
    let bar = shell::titlebar_menubar(label);
    if compact {
        return region.child(
            bar.child(
                shell::titlebar_menu_compact_button(
                    COMPACT_MENU_KEY,
                    t("window.menu.ariaLabel"),
                    active.is_some(),
                    move |s: &mut State, tx| {
                        if s.titlebar_menu.open.is_some() {
                            s.titlebar_menu.dismiss();
                            tx.instant();
                        } else {
                            open_menu(s, OpenMenu::Compact, tx);
                        }
                    },
                )
                .tab_index(if skip_tab { -1 } else { 0 }),
            ),
        );
    }
    region.child(bar.children(Menu::ALL.map(|menu| {
        let key = menu.key();
        shell::titlebar_menu_button(
            key,
            t(key),
            active == Some(OpenMenu::Menu(menu)),
            move |s: &mut State, tx| {
                if s.titlebar_menu.open == Some(OpenMenu::Menu(menu)) {
                    s.titlebar_menu.dismiss();
                    tx.instant();
                } else {
                    open_menu(s, OpenMenu::Menu(menu), tx);
                }
            },
            move |s: &mut State, inside, tx| {
                if inside
                    && matches!(s.titlebar_menu.open, Some(OpenMenu::Menu(_)))
                    && s.titlebar_menu.open != Some(OpenMenu::Menu(menu))
                {
                    s.titlebar_menu.open = Some(OpenMenu::Menu(menu));
                    s.titlebar_menu.open_in_submenu = false;
                    tx.instant();
                }
            },
        )
        .tab_index(if skip_tab { -1 } else { 0 })
    })))
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn can_reload_view(s: &State) -> bool {
    workspace::active_session(s).is_some()
        || s.screen.launcher().is_some_and(|l| l.connection.is_some())
        || s.commands.is_some()
        || s.phase == crate::Phase::Failed
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn reload_view(s: &mut State, force: bool, tx: &mut Tx) {
    if !can_reload_view(s) {
        return;
    }
    if force && s.screen.launcher().is_some_and(|l| l.connection.is_some()) {
        s.revision = s.revision.wrapping_add(1);
        crate::settings::refresh(s);
        if let Some(a) = s.agent.as_mut() {
            a.refresh_controls();
        }
    }
    if let Some(id) = workspace::active_session(s).map(str::to_owned) {
        crate::launcher::reload_session(s, id, tx);
        crate::launcher::refresh_projects(s);
    } else if s.commands.is_some() || s.phase == crate::Phase::Failed {
        crate::retry_connection(s, tx);
    } else {
        crate::launcher::list(s, false);
        crate::launcher::refresh_projects(s);
        tx.instant();
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn new_window(_: &mut State, _: &mut Tx) {
    if cfg!(test)
        || shell::is_headless()
        || rune_theme_codenomad::automation::refuse_native_activation(
            "Automation cannot open a separate native window",
        )
    {
        return;
    }
    if let Err(error) = crate::platform::launch::spawn_window("--new-window", true, None) {
        eprintln!("[startup] could not open a window: {error}");
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn hotkey_hint(s: &State, action: &str) -> Option<String> {
    let label = crate::settings::shortcut_label(s, action);
    (!label.is_empty()).then_some(label)
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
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

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn compact_menu_entries() -> Vec<TitlebarMenuEntry<State>> {
    Menu::ALL
        .into_iter()
        .map(|menu| TitlebarMenuEntry::Item {
            id: menu.key(),
            label: t(menu.key()).to_owned(),
            enabled: true,
            checked: None,
            shortcut: None,
            on_select: Rc::new(move |s: &mut State, tx: &mut Tx| {
                s.titlebar_menu.open = Some(OpenMenu::Menu(menu));
                s.titlebar_menu.open_in_submenu = false;
                tx.focus("titlebar-menu-popover", tx.focus_visible());
                tx.instant();
            }),
        })
        .collect()
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn build_overlay(s: &State, desktop: Desktop, layer: &mut Vec<El>) {
    let Some(open) = s.titlebar_menu.open else {
        return;
    };
    let compact = s.titlebar_menu.compact.get();
    if !compact && open == OpenMenu::Compact {
        return;
    }
    let (anchor, label, menu_entries, nav_menu) = match open {
        OpenMenu::Compact => (
            COMPACT_MENU_KEY,
            t("window.menu.ariaLabel"),
            compact_menu_entries(),
            None,
        ),
        OpenMenu::Menu(menu) => (
            if compact {
                COMPACT_MENU_KEY
            } else {
                menu.key()
            },
            t(menu.key()),
            entries(s, menu, desktop),
            Some(menu),
        ),
    };
    shell::titlebar_menu_popover(
        anchor,
        s.titlebar_menu
            .edit_target
            .as_ref()
            .map_or(anchor, EditTarget::anchor),
        label,
        menu_entries,
        |s: &mut State, tx| {
            if s.titlebar_menu.dismiss() {
                tx.instant();
            }
        },
        move |s: &mut State, forward, tx| {
            if let Some(menu) = nav_menu {
                let next = menu.step(forward);
                s.titlebar_menu.open = Some(OpenMenu::Menu(next));
                s.titlebar_menu.open_in_submenu = false;
                tx.focus("titlebar-menu-popover", true);
                tx.instant();
            }
        },
        layer,
    );
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn entries(s: &State, menu: Menu, desktop: Desktop) -> Vec<TitlebarMenuEntry<State>> {
    use accelerators::Action;
    let hint = |action: Action| action.hint(desktop);
    match menu {
        Menu::File => {
            let can_open = crate::shell::workspace_open::can_open(s);
            let can_browse =
                desktop != Desktop::Windows && !crate::shell::shortcut_blocked_for_menu(s);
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
                    move |s, tx| {
                        if crate::shell::workspace_open::can_open(s) {
                            crate::shell::workspace_open::open(s, WorkspaceTarget::Folder);
                        } else if can_browse {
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
                            if !rune_theme_codenomad::automation::refuse_native_activation(
                                "Automation cannot quit CodeNomad from its menu",
                            ) {
                                super::close_reason::arm(super::close_reason::CloseCause::FileQuit);
                                crate::settings::request_quit(s, tx);
                            }
                        } else {
                            close_from_menu(s, tx);
                        }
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
                        crate::composer::clipboard::apply_edit_action(s, command, tx);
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
            let project = !crate::shell::launcher_replaces_project(s)
                && s.screen.launcher().is_some_and(|l| l.project.is_some());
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
                TitlebarMenuEntry::Separator,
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
                        devtools::toggle(s, tx);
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
                    crate::shell::zoom_reset,
                ),
                menu_item(
                    "titlebar-menu-zoom-in",
                    t("window.menu.native.zoomIn"),
                    s.ui_zoom < shell::MAX_UI_ZOOM - 1e-3,
                    None,
                    hint(Action::ZoomIn),
                    crate::shell::zoom_in,
                ),
                menu_item(
                    "titlebar-menu-zoom-out",
                    t("window.menu.native.zoomOut"),
                    s.ui_zoom > shell::MIN_UI_ZOOM + 1e-3,
                    None,
                    hint(Action::ZoomOut),
                    crate::shell::zoom_out,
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
            let blocked = crate::shell::shortcut_blocked_for_menu(s);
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
                    workspace::can_new(s) && !blocked,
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
                    hint(Action::Close),
                    close_from_menu,
                ),
            ]
        }
        Menu::Help => help_entries(),
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn minimize(_: &mut State, tx: &mut Tx) {
    if !rune_theme_codenomad::automation::refuse_native_activation(
        "Automation cannot minimize the native window",
    ) {
        tx.minimize();
    }
}

pub(crate) fn handle_key(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    if let Some(desktop) = Desktop::CURRENT {
        return accelerators::dispatch(desktop, s, event, tx);
    }
    let _ = (s, event, tx);
    false
}

#[cfg(windows)]
pub(crate) fn handle_new_window_key(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    accelerators::dispatch_windows_new_window(s, event, tx)
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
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
        menu_item(
            "titlebar-menu-get-updates",
            t("window.menu.native.getUpdates"),
            true,
            None,
            None,
            crate::launcher::trigger_desktop_update_check,
        ),
        TitlebarMenuEntry::Separator,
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

#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    #[cfg(windows)]
    use crate::{
        platform::updater::{self, CheckResult},
        settings::preferences_requested,
        shell::notifications,
    };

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
                        assert!(entries(&state, menu, desktop).iter().any(|entry| matches!(
                            entry,
                            TitlebarMenuEntry::Item { id: actual, shortcut, label, .. }
                                if *actual == id && shortcut.as_deref() == chord && label == translated
                        )), "{language}: {id}");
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
                        TitlebarMenuEntry::Item { id, enabled, .. } if id == target_id => {
                            Some(enabled)
                        }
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
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenMenu {
    Compact,
    Menu(Menu),
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    File,
    Edit,
    View,
    Window,
    Help,
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
impl Menu {
    const ALL: [Self; 5] = [Self::File, Self::Edit, Self::View, Self::Window, Self::Help];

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

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
fn menus(_: &State, _: bool, _: bool) -> El {
    row()
}
