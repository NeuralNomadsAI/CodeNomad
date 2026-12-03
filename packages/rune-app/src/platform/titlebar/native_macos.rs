//! The macOS menu bar holds the window's File, View, Window and Help entries, which then no
//! longer show in the window, as in the Tauri app. AppKit keeps its own app menu, its Edit
//! menu (routed to the focused field) and its Window items.
use super::{Menu, accelerators::Action, entries};
use crate::{State, platform::Desktop};
use rune::{AppHandle, MenuItem, Shortcut, Tx};
use rune_theme_codenomad::shell::TitlebarMenuEntry;
use std::cell::RefCell;

/// Top-level menus by the names AppKit's own menus use, so Window joins the system one; Rune
/// titles them with the app's localized menu labels.
const MENUS: [(Menu, &str); 4] = [
    (Menu::File, "File"),
    (Menu::View, "View"),
    (Menu::Window, "Window"),
    (Menu::Help, "Help"),
];
/// Entries AppKit's Window menu already offers.
const SYSTEM: [&str; 2] = ["titlebar-menu-minimize", "titlebar-menu-maximize"];

#[derive(Default)]
pub(super) struct NativeMenus {
    handle: Option<AppHandle<State>>,
    /// The items last handed to AppKit, as compared text.
    shown: RefCell<String>,
}

impl NativeMenus {
    /// Whether the menu bar holds the entries (headless runs keep them in the window).
    pub(super) fn attached(&self) -> bool {
        self.handle.is_some()
    }
}

pub(super) fn attach(s: &mut State, handle: AppHandle<State>) {
    s.titlebar_menu.native.handle = Some(handle);
}

/// Hands the current entries to the menu bar when a label, state or shortcut changed.
pub(super) fn sync(s: &State) {
    let Some(handle) = &s.titlebar_menu.native.handle else {
        return;
    };
    let mut seen = String::new();
    let mut items = Vec::new();
    for (menu, name) in MENUS {
        let kept: Vec<_> = entries(s, menu, Desktop::Mac)
            .into_iter()
            .filter(|entry| entry_id(entry).is_none_or(|id| !SYSTEM.contains(&id)))
            .collect();
        // A separator stays only between two entries.
        let mut pending_separator = false;
        let mut any = false;
        for entry in kept {
            if matches!(entry, TitlebarMenuEntry::Separator) {
                pending_separator = any;
                continue;
            }
            if std::mem::take(&mut pending_separator) {
                items.extend(
                    native_item(menu, TitlebarMenuEntry::Separator, &mut seen)
                        .map(|item| item.menu(name)),
                );
            }
            items.extend(native_item(menu, entry, &mut seen).map(|item| item.menu(name)));
            any = true;
        }
    }
    if *s.titlebar_menu.native.shown.borrow() != seen {
        let _ = handle.set_menu(items);
        *s.titlebar_menu.native.shown.borrow_mut() = seen;
    }
}

fn entry_id(entry: &TitlebarMenuEntry<State>) -> Option<&'static str> {
    match entry {
        TitlebarMenuEntry::Item { id, .. } | TitlebarMenuEntry::Submenu { id, .. } => Some(id),
        TitlebarMenuEntry::Separator => None,
    }
}

fn native_item(
    menu: Menu,
    entry: TitlebarMenuEntry<State>,
    seen: &mut String,
) -> Option<MenuItem<State>> {
    Some(match entry {
        TitlebarMenuEntry::Separator => {
            seen.push_str("-\n");
            MenuItem::separator()
        }
        TitlebarMenuEntry::Item {
            id,
            label,
            enabled,
            checked,
            ..
        } => {
            let shortcut = key_equivalent(id);
            seen.push_str(&format!(
                "{id}\t{label}\t{enabled}\t{checked:?}\t{shortcut:?}\n"
            ));
            let item = MenuItem::with_action(label, move |s: &mut State, tx| pick(s, menu, id, tx))
                .id(id)
                .enabled(enabled)
                .checked(checked.unwrap_or(false));
            // The window's own key handling keeps these chords; the menu shows them.
            match shortcut {
                Some(shortcut) => item.key_equivalent(shortcut).keys_first(),
                None => item,
            }
        }
        TitlebarMenuEntry::Submenu {
            id,
            label,
            enabled,
            items,
            ..
        } => {
            seen.push_str(&format!("{id}\t{label}\t{enabled}\t[\n"));
            let children: Vec<_> = items
                .into_iter()
                .filter_map(|child| native_item(menu, child, seen))
                .collect();
            seen.push_str("]\n");
            MenuItem::submenu(label, children).id(id).enabled(enabled)
        }
    })
}

fn key_equivalent(id: &str) -> Option<Shortcut> {
    let action = match id {
        "titlebar-menu-new-window" => Action::NewWindow,
        "titlebar-menu-window-close" => Action::Close,
        "titlebar-menu-reload" => Action::Reload,
        "titlebar-menu-force-reload" => Action::ForceReload,
        "titlebar-menu-reset-zoom" => Action::ResetZoom,
        "titlebar-menu-zoom-in" => Action::ZoomIn,
        "titlebar-menu-zoom-out" => Action::ZoomOut,
        "titlebar-menu-fullscreen" => Action::FullScreen,
        _ => return None,
    };
    action.chord(Desktop::Mac)?.to_string().parse().ok()
}

/// Runs the entry `id` of `menu` as it stands now, as a pick in the window's menu would.
fn pick(s: &mut State, menu: Menu, id: &str, tx: &mut Tx) {
    fn find(entries: Vec<TitlebarMenuEntry<State>>, id: &str) -> Option<TitlebarMenuEntry<State>> {
        entries.into_iter().find_map(|entry| match entry {
            TitlebarMenuEntry::Item { id: own, .. } if own == id => Some(entry),
            TitlebarMenuEntry::Submenu { items, .. } => find(items, id),
            _ => None,
        })
    }
    if let Some(TitlebarMenuEntry::Item {
        enabled: true,
        on_select,
        ..
    }) = find(entries(s, menu, Desktop::Mac), id)
    {
        on_select(s, tx);
    }
}
