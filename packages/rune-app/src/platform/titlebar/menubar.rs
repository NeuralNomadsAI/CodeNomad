use super::{EditTarget, Menu, OpenMenu, entries};
use crate::{State, platform::Desktop, strings::t};
use rune::{El, Tx, row};
use rune_theme_codenomad::shell::{self, TitlebarMenuEntry};
use std::rc::Rc;

pub(super) const COMPACT_MENU_KEY: &str = "window.menu.compact";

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

pub(super) fn menus(s: &State, compact: bool, skip_tab: bool) -> El {
    // The menu bar holds them on macOS.
    if cfg!(target_os = "macos") && s.titlebar_menu.native_attached() {
        return row();
    }
    let active = s.titlebar_menu.open;
    let label = t("window.menu.ariaLabel");
    let region = row().role("navigation").label(label);
    let bar = shell::titlebar_menubar(label);
    if compact {
        return region.child(bar.child(shell::titlebar_menu_compact_button(
            COMPACT_MENU_KEY,
            t("window.menu.ariaLabel"),
            active.is_some(),
            skip_tab,
            move |s: &mut State, tx| {
                if s.titlebar_menu.open.is_some() {
                    s.titlebar_menu.dismiss();
                    tx.instant();
                } else {
                    open_menu(s, OpenMenu::Compact, tx);
                }
            },
        )));
    }
    region.child(bar.children(Menu::ALL.map(|menu| {
        let key = menu.key();
        shell::titlebar_menu_button(
            key,
            t(key),
            active == Some(OpenMenu::Menu(menu)),
            skip_tab,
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
    })))
}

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

pub(super) fn build_overlay(s: &State, desktop: Desktop, layer: &mut Vec<El>) {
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
