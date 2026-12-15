//! The window's titlebar menus as native top-level menus (the macOS system menu bar).
//!
//! Kept distinct from the in-window titlebar [`super::titlebar_menubar`] and context/action menus.
//!
//! Verified `rune-kit` (`51bc5b5`) gaps preventing `rune_kit::native_menu_bar` /
//! `Menubar::from_menu_items` drop-in across native and in-window bars:
//! - `overlays/menu/menubar/native.rs:328-341, 370`: `Menubar::from_menu_items` groups by
//!   `MenuLocation::Named` and localizes top-level titles only via `rune::Label::Menu`, not
//!   CodeNomad's 10-locale catalogue (`window.menu.*`).
//! - `overlays/menu/menubar/native.rs:394-410`: `native_menu_bar` builds triggers and overlays in
//!   one `.build(kit, layer)` call with no split `build_triggers`/`build_overlay` or compact mode.
//! - `overlays/menu/menubar/native.rs:249-265, 388-389`: `from_menu_items` derives shortcut labels
//!   only from executable `MenuItem::key_equivalent` and installs global shortcut handlers directly,
//!   whereas CodeNomad displays custom hints while keeping execution in its guarded hotkey layer.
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
        } => {
            let mut item =
                MenuItem::with_action(label, move |s: &mut S, tx: &mut Tx| pick(s, menu, id, tx))
                    .id(id)
                    .enabled(enabled);
            if let Some(checked) = checked {
                item = item.checked(checked);
            }
            item
        }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    #[derive(Default)]
    struct BarState {
        picks: Vec<(usize, &'static str)>,
    }

    fn record_pick(s: &mut BarState, menu: usize, id: &'static str, _: &mut Tx) {
        s.picks.push((menu, id));
    }

    #[test]
    fn native_item_preserves_checkable_enabled_separator_submenu_and_single_invoke() {
        let noop: Rc<dyn Fn(&mut BarState, &mut Tx)> = Rc::new(|_, _| {});
        let sub_toggle: Rc<dyn Fn(&mut BarState, bool, &mut Tx)> = Rc::new(|_, _, _| {});

        let plain = native_item(
            0,
            TitlebarMenuEntry::Item {
                id: "file-quit",
                label: "Quit".into(),
                enabled: true,
                checked: None,
                shortcut: Some("Cmd+Q".into()),
                on_select: Rc::clone(&noop),
            },
            record_pick,
        );
        assert_eq!(plain.item_id(), "file-quit");
        assert_eq!(plain.title(), "Quit");
        assert!(plain.is_enabled());
        assert_eq!(
            plain.checked_state(),
            None,
            "non-checkable command must not be marked checkable"
        );
        assert!(
            plain.key_equivalent_shortcut().is_none(),
            "native menu bar leaves shortcut execution to the guarded window dispatcher"
        );

        let checked_on = native_item(
            1,
            TitlebarMenuEntry::Item {
                id: "view-left",
                label: "Left Panel".into(),
                enabled: true,
                checked: Some(true),
                shortcut: None,
                on_select: Rc::clone(&noop),
            },
            record_pick,
        );
        assert_eq!(checked_on.checked_state(), Some(true));

        let checked_off = native_item(
            1,
            TitlebarMenuEntry::Item {
                id: "view-right",
                label: "Right Panel".into(),
                enabled: false,
                checked: Some(false),
                shortcut: None,
                on_select: Rc::clone(&noop),
            },
            record_pick,
        );
        assert!(!checked_off.is_enabled());
        assert_eq!(checked_off.checked_state(), Some(false));

        let sep = native_item(0, TitlebarMenuEntry::Separator, record_pick);
        assert!(sep.is_separator());

        let submenu = native_item(
            0,
            TitlebarMenuEntry::Submenu {
                id: "open-in",
                label: "Open In".into(),
                enabled: true,
                open: false,
                on_open: sub_toggle,
                items: vec![
                    TitlebarMenuEntry::Item {
                        id: "open-zed",
                        label: "Zed".into(),
                        enabled: true,
                        checked: None,
                        shortcut: None,
                        on_select: noop,
                    },
                    TitlebarMenuEntry::Separator,
                ],
            },
            record_pick,
        );
        assert!(submenu.is_submenu());
        assert_eq!(submenu.item_id(), "open-in");
        let children = submenu.children().expect("submenu children");
        assert_eq!(children.len(), 2);
        assert_eq!(children[0].item_id(), "open-zed");
        assert!(children[1].is_separator());

        let mut state = BarState::default();
        let mut tx = Tx::default();
        assert!(plain.invoke(&mut state, &mut tx));
        assert!(!checked_off.invoke(&mut state, &mut tx));
        assert!(!sep.invoke(&mut state, &mut tx));
        assert!(!submenu.invoke(&mut state, &mut tx));
        assert!(children[0].invoke(&mut state, &mut tx));
        assert_eq!(state.picks, vec![(0, "file-quit"), (0, "open-zed")]);
    }
}
