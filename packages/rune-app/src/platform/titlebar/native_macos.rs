//! The macOS menu bar holds the window's File, View, Window and Help entries, which then no
//! longer show in the window, as in the Tauri app. AppKit keeps its own app menu, its Edit
//! menu (routed to the focused field) and its Window items. Shortcuts stay with the window's
//! key handling and its guards; the menu bar shows none of its own.
use super::{Menu, entries};
use crate::{State, platform::Desktop, strings::locale};
use rune::Tx;
use rune_theme_codenomad::shell::{self, MenuBar, TitlebarMenuEntry};
use std::cell::RefCell;

/// Top-level menus by the names AppKit's own menus use, so Window joins the system one.
const MENUS: [(Menu, &str); 4] = [
    (Menu::File, "File"),
    (Menu::View, "View"),
    (Menu::Window, "Window"),
    (Menu::Help, "Help"),
];
/// Entries AppKit's Window menu already offers. File keeps Close Window: AppKit's Close sends
/// Cmd+W, which closes the project tab.
const SYSTEM: [&str; 3] = [
    "titlebar-menu-minimize",
    "titlebar-menu-maximize",
    "titlebar-menu-window-close",
];
/// Always available, like AppKit's own Quit: the action settles an open Preferences window itself.
const QUIT_COMPLETELY: &str = "titlebar-menu-quit-completely";

#[derive(Default)]
pub(super) struct NativeMenus {
    /// Set once the menu bar took the entries; cleared if it refuses them.
    bar: RefCell<Option<MenuBar<State>>>,
    /// The entries last handed to AppKit, as compared text.
    shown: RefCell<String>,
}

impl NativeMenus {
    /// Whether the menu bar holds the entries, from its first accepted snapshot on; otherwise the
    /// window draws them.
    pub(super) fn attached(&self) -> bool {
        self.bar.borrow().is_some() && !self.shown.borrow().is_empty()
    }
}

pub(super) fn attach(s: &mut State, bar: MenuBar<State>) {
    // A headless run has no menu bar.
    if !shell::is_headless() {
        *s.titlebar_menu.native.bar.borrow_mut() = Some(bar);
    }
}

/// Hands the current entries to the menu bar when a label or state changed. True when the
/// entries moved to the menu bar or back to the window, which must draw again.
pub(super) fn sync(s: &State) -> bool {
    let native = &s.titlebar_menu.native;
    if native.bar.borrow().is_none() {
        return false;
    }
    let was_attached = native.attached();
    // Menu titles go through the label translator, which must speak the entries' language.
    let locale = locale();
    if super::sync_locale(&s.titlebar_menu, locale) {
        s.titlebar_menu.native_locale_repaint.set(true);
    }
    let menus: Vec<_> = MENUS
        .map(|(menu, name)| (name, shown_entries(s, menu)))
        .into();
    let mut seen = format!("{locale}\n");
    for (_, entries) in &menus {
        entries.iter().for_each(|entry| describe(entry, &mut seen));
    }
    // AppKit reports a failed installation after the snapshot was queued.
    let failed = native.bar.borrow().as_ref().is_some_and(MenuBar::failed);
    let refused = failed
        || *native.shown.borrow() != seen
            && native
                .bar
                .borrow()
                .as_ref()
                .is_some_and(|bar| !bar.set(menus, pick));
    if refused {
        // The window draws its menus again.
        native.bar.borrow_mut().take();
    }
    *native.shown.borrow_mut() = seen;
    // The window redraws when its menus move to the menu bar or come back.
    refused || !was_attached && native.attached()
}

/// The entries of `menu` the menu bar shows: AppKit's own left out, separators only between two
/// entries.
fn shown_entries(s: &State, menu: Menu) -> Vec<TitlebarMenuEntry<State>> {
    let blocked = blocked(s);
    let mut shown = Vec::new();
    let mut pending_separator = false;
    for mut entry in entries(s, menu, Desktop::Mac) {
        if blocked {
            disable(&mut entry);
        }
        match &entry {
            TitlebarMenuEntry::Separator => pending_separator = !shown.is_empty(),
            TitlebarMenuEntry::Item { id, .. } | TitlebarMenuEntry::Submenu { id, .. }
                if SYSTEM.contains(id) => {}
            _ => {
                if std::mem::take(&mut pending_separator) {
                    shown.push(TitlebarMenuEntry::Separator);
                }
                shown.push(entry);
            }
        }
    }
    shown
}

/// The entries act on the main window: they wait while a modal covers it or another window
/// (Preferences) has focus, since the menu bar stays the main window's.
fn blocked(s: &State) -> bool {
    (s.titlebar_menu.hooks.shell.shortcut_blocked_for_menu)(s)
        || !s.notifications.main_window_focused()
}

fn disable(entry: &mut TitlebarMenuEntry<State>) {
    match entry {
        TitlebarMenuEntry::Separator
        | TitlebarMenuEntry::Item {
            id: QUIT_COMPLETELY,
            ..
        } => {}
        TitlebarMenuEntry::Item { enabled, .. } | TitlebarMenuEntry::Submenu { enabled, .. } => {
            *enabled = false
        }
    }
}

fn describe(entry: &TitlebarMenuEntry<State>, seen: &mut String) {
    match entry {
        TitlebarMenuEntry::Separator => seen.push_str("-\n"),
        TitlebarMenuEntry::Item {
            id,
            label,
            enabled,
            checked,
            ..
        } => {
            seen.push_str(&format!("{id}\t{label}\t{enabled}\t{checked:?}\n"));
        }
        TitlebarMenuEntry::Submenu {
            id,
            label,
            enabled,
            items,
            ..
        } => {
            seen.push_str(&format!("{id}\t{label}\t{enabled}\t[\n"));
            items.iter().for_each(|child| describe(child, seen));
            seen.push_str("]\n");
        }
    }
}

/// Runs the entry `id` of the menu at `index` as it stands now, as a pick in the window's menu
/// would.
fn pick(s: &mut State, index: usize, id: &'static str, tx: &mut Tx) {
    fn find(entries: Vec<TitlebarMenuEntry<State>>, id: &str) -> Option<TitlebarMenuEntry<State>> {
        entries.into_iter().find_map(|entry| match entry {
            TitlebarMenuEntry::Item { id: own, .. } if own == id => Some(entry),
            TitlebarMenuEntry::Submenu { items, .. } => find(items, id),
            _ => None,
        })
    }
    let Some((menu, _)) = MENUS.get(index) else {
        return;
    };
    // A pick racing a modal or another window's focus waits like the window's menus.
    if id != QUIT_COMPLETELY && blocked(s) {
        return;
    }
    if let Some(TitlebarMenuEntry::Item {
        enabled: true,
        on_select,
        ..
    }) = find(entries(s, *menu, Desktop::Mac), id)
    {
        on_select(s, tx);
    }
}
