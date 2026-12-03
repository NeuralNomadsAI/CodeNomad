//! The window's titlebar menus as native top-level menus (the macOS menu bar).
use super::TitlebarMenuEntry;
use rune::{AppHandle, MenuItem, Tx};

/// Runs the entry `id` of the menu at `menu` (its index in the list handed to `set`).
pub type MenuBarPick<S> = fn(&mut S, usize, &'static str, &mut Tx);

pub struct MenuBar<S: 'static> {
    handle: AppHandle<S>,
}

impl<S: 'static> MenuBar<S> {
    pub fn new(handle: AppHandle<S>) -> Self {
        Self { handle }
    }

    /// Replaces the app's native menus with `menus`, each named as AppKit names its own (so
    /// "Window" joins the system menu; titles go through the localized menu labels). Picking an
    /// item calls `pick`. False when the platform refuses them.
    pub fn set(
        &self,
        menus: Vec<(&'static str, Vec<TitlebarMenuEntry<S>>)>,
        pick: MenuBarPick<S>,
    ) -> bool {
        let items = menus
            .into_iter()
            .enumerate()
            .flat_map(|(index, (name, entries))| {
                entries
                    .into_iter()
                    .map(move |entry| native_item(index, entry, pick).menu(name))
            });
        self.handle.set_menu(items).is_ok()
    }

    /// Whether AppKit failed to install a snapshot `set` queued.
    pub fn failed(&self) -> bool {
        !self.handle.take_menu_errors().is_empty()
    }
}

fn native_item<S: 'static>(
    menu: usize,
    entry: TitlebarMenuEntry<S>,
    pick: MenuBarPick<S>,
) -> MenuItem<S> {
    match entry {
        TitlebarMenuEntry::Separator => MenuItem::separator(),
        TitlebarMenuEntry::Item {
            id,
            label,
            enabled,
            checked,
            ..
        } => MenuItem::with_action(label, move |s: &mut S, tx: &mut Tx| pick(s, menu, id, tx))
            .id(id)
            .enabled(enabled)
            .checked(checked.unwrap_or(false)),
        TitlebarMenuEntry::Submenu {
            id,
            label,
            enabled,
            items,
            ..
        } => MenuItem::submenu(
            label,
            items
                .into_iter()
                .map(|child| native_item(menu, child, pick)),
        )
        .id(id)
        .enabled(enabled),
    }
}
