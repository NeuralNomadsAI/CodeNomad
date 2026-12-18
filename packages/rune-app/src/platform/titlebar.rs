use crate::{State, platform::Desktop, strings::locale};
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
use rune::row;
use rune::{Cx, El, Tx};
use rune_theme_codenomad::shell;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use std::rc::Rc;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod accelerators;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod actions;
mod app;
#[cfg(any(windows, target_os = "linux"))]
mod devtools;
mod hooks;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod items;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
mod menubar;
#[cfg(target_os = "macos")]
mod native_macos;
#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
mod tests;

pub use app::run;
pub(crate) use hooks::Hooks;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use hooks::ShellHooks;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) use hooks::{LauncherHooks, MenuHooks};

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use actions::{close_from_accelerator, minimize, new_window, reload_view};
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use items::entries;
#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
use menubar::{build_overlay, menus};

pub(crate) struct MenuState {
    pub(super) hooks: Hooks,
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
    tx.toggle_full_screen();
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
