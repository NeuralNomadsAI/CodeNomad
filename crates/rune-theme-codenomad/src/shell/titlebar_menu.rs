//! In-window dropdown menus for the desktop titlebar (`role="menubar"` / `role="menu"`).
//!
//! Rune Kit's non-modal [`rune_kit::Menu`] keeps adjacent triggers hoverable and consumes outside
//! presses; triggers use `rune_kit::headless::{Listbox::as_menubar, MenuItem, anchor_trigger}` and
//! submenus share [`super::popover`] plus `rune_kit::headless::escape_dismiss_tx`.
//!
//! Verified `rune-kit` (`51bc5b5`) gaps preventing full styled `rune_kit::Menubar` / `MenuItem`
//! drop-in:
//! - `overlays/menu/menubar.rs:542-575`: `Menubar::compact_trigger` opens the first top-level menu
//!   directly instead of CodeNomad's narrow-viewport top-level menu picker (`OpenMenu::Compact`).
//! - `overlays/menu/menubar.rs:534-540, 608-616` and `overlays/menu/menubar/input.rs:118, 197`:
//!   `Menubar` has no `skip_tab` (`tab_index(-1)`) mode for triggers when floating drawers cover
//!   the shell, and `press_on_down()` conflicts with `titlebar.rs` snapshotting focused editor
//!   state before focus moves into the menu.
//! - `overlays/menu/menubar.rs:678-680, 709`: `Menubar` keys each open menu `{menu_key}-menu`
//!   instead of the single stable `"titlebar-menu-popover"` surface key expected by shell callers.
//! - `overlays/menu/mod.rs:602`: `MenuEntry::Separator` renders a bare `el().h(1.0)` without
//!   `role="separator"` (unlike `rune_kit::Divider` / `primitives::horizontal_divider`).
//! - `overlays/menu/item.rs:516-533`: `MenuItem::shortcut` renders plain `text` instead of
//!   `rune_kit::Keybind` (`role="group"`), and leading check slots disappear when no item in the
//!   current menu is checkable (breaking cross-menu label alignment across File/Edit/View).
use super::popover::{
    PopoverBorder, PopoverElevation, PopoverTransition, anchor_surface, overlay_chrome,
};
use crate::{
    Length, Space, TextRole,
    button::{Button, ControlSize},
    kit, layout,
    shell::icons,
    tokens,
};
use rune::{El, Key, KeyEvent, Mods, Tx, el, row, text};
use rune_kit::{
    Placement,
    headless::{Listbox, MenuItem, anchor_trigger, escape_dismiss_tx, trigger_key},
};
use std::rc::Rc;

const MENU_MIN_WIDTH: f32 = 220.0;
const SUBMENU_MIN_WIDTH: f32 = 160.0;
const ITEM_HEIGHT: f32 = 28.0;
const CHECK_SLOT_WIDTH: f32 = 16.0;

pub type MenuAction<S> = Rc<dyn Fn(&mut S, &mut Tx)>;
pub type SubmenuToggle<S> = Rc<dyn Fn(&mut S, bool, &mut Tx)>;
type OpenSubmenu<S> = (
    &'static str,
    String,
    SubmenuToggle<S>,
    Vec<TitlebarMenuEntry<S>>,
);

pub fn focused_titlebar_editor(elements: &[rune::ElementInfo]) -> Option<(String, String)> {
    let field = elements
        .iter()
        .find(|el| el.focused && !el.inert && (el.role == "textbox" || el.edit_range.is_some()))?;
    // Text inputs often share the leaf key `input`; focus the nearest unique
    // owner whose first focusable control is this exact field.
    let inside = |path: &str, parent: &str| {
        path == parent
            || path
                .strip_prefix(parent)
                .is_some_and(|tail| tail.starts_with('/'))
    };
    let anchor = elements.iter().rev().find_map(|el| {
        let key = el.key.as_ref()?;
        if !inside(&field.path, &el.path)
            || elements
                .iter()
                .any(|other| other.key.as_ref() == Some(key) && other.path != el.path)
        {
            return None;
        }
        let first = elements
            .iter()
            .find(|child| child.focusable && !child.inert && inside(&child.path, &el.path))?;
        (first.path == field.path).then(|| key.clone())
    })?;
    Some((anchor, field.path.clone()))
}

pub enum TitlebarMenuEntry<S> {
    Item {
        id: &'static str,
        label: String,
        enabled: bool,
        checked: Option<bool>,
        shortcut: Option<String>,
        on_select: MenuAction<S>,
    },
    Submenu {
        id: &'static str,
        label: String,
        enabled: bool,
        open: bool,
        on_open: SubmenuToggle<S>,
        items: Vec<TitlebarMenuEntry<S>>,
    },
    Separator,
}

pub fn titlebar_menubar(label: &str) -> El {
    // Roving focus group handles Left/Right/Home/End across closed triggers while `tab_index(-1)`
    // from `skip_tab` still keeps triggers out of Tab order when floating surfaces cover the shell.
    Listbox::new("titlebar-menubar")
        .as_menubar()
        .label(label)
        .build()
}

fn wire_menubar_trigger_keys<S: 'static>(button: El, active: bool, activate: MenuAction<S>) -> El {
    if active {
        return button;
    }
    button.chain_on_key(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
        if ev.mods != Mods::default() || !matches!(ev.key, Key::Down | Key::Up) {
            return false;
        }
        if !tx.key_repeat() {
            activate(s, tx);
        }
        true
    })
}

fn menu_trigger(key: &str, label: &str, active: bool, skip_tab: bool, button: El) -> El {
    let mut item = MenuItem::new(key, label)
        .has_popup(rune::HasPopup::Menu)
        .expanded(active)
        .visual(button.preserve_focus_on_press(true));
    if active {
        item = item.controls("titlebar-menu-popover");
    }
    let button = item
        .build_menu_item_unkeyed(active)
        .tab_index(if skip_tab { -1 } else { 0 });
    // `role("none")` keeps `role="menuitem"` triggers direct accessible children of `role="menubar"`
    // while preserving `{key}-trigger` for anchoring and focus return.
    anchor_trigger(trigger_key(key), Some(button)).role("none")
}

/// Top-level titlebar menu trigger button with active state and optional hover-switch.
pub fn titlebar_menu_button<S: 'static>(
    key: &'static str,
    label: &str,
    active: bool,
    skip_tab: bool,
    activate: impl Fn(&mut S, &mut Tx) + 'static,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let activate: MenuAction<S> = Rc::new(activate);
    let press_activate = Rc::clone(&activate);
    let mut btn = Button::ghost(label)
        .muted(true)
        .control_size(ControlSize::Small);
    if active {
        let fill = t.color("menu-item-hover-bg");
        btn = btn.skin(
            rune_kit::ButtonSkin::for_variant(&kit(dark), rune_kit::ButtonVariant::GhostMuted)
                .ink(t.color("text-primary"))
                .fill(fill)
                .hover(rune::Color::TRANSPARENT),
        );
    }
    let btn = wire_menubar_trigger_keys(
        btn.key(key)
            .on_press_tx(move |s, tx| press_activate(s, tx))
            .build()
            .focus_ring(
                t.metric("windowIconFocus", "outlineWidth").px(),
                t.metric("windowIconFocus", "outlineOffset").px(),
                t.color("focus-ring-color"),
            )
            .on_hover_change(on_hover),
        active,
        activate,
    );
    menu_trigger(key, label, active, skip_tab, btn)
}

/// Compact titlebar menu trigger shown at narrow widths so top-level menus never collide with
/// window caption buttons.
pub fn titlebar_menu_compact_button<S: 'static>(
    key: &'static str,
    label: &str,
    active: bool,
    skip_tab: bool,
    activate: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let size = tokens(layout::dark()).length(Length::ControlSmall).px();
    let activate: MenuAction<S> = Rc::new(activate);
    let press_activate = Rc::clone(&activate);
    let button = wire_menubar_trigger_keys(
        crate::icon_button::IconButton::disclosure(&icons::MORE_HORIZONTAL, label, active)
            .profile(crate::icon_button::IconButtonProfile::Compact)
            .size(size)
            .key(key)
            .no_help()
            .on_press_tx(move |s, tx| press_activate(s, tx))
            .build(),
        active,
        activate,
    );
    menu_trigger(key, label, active, skip_tab, button)
}

fn first_enabled_id<S>(entries: &[TitlebarMenuEntry<S>]) -> Option<&'static str> {
    entries.iter().find_map(|entry| match entry {
        TitlebarMenuEntry::Item {
            id, enabled: true, ..
        }
        | TitlebarMenuEntry::Submenu {
            id, enabled: true, ..
        } => Some(*id),
        _ => None,
    })
}

fn close_other_submenus<S>(
    closers: &[(&'static str, SubmenuToggle<S>)],
    keep: Option<&'static str>,
    s: &mut S,
    tx: &mut Tx,
) {
    for (id, close) in closers {
        if keep != Some(*id) {
            close(s, false, tx);
        }
    }
}

fn build_menu_rows<S: 'static>(
    entries: Vec<TitlebarMenuEntry<S>>,
    sep_prefix: &str,
) -> (Vec<El>, Vec<OpenSubmenu<S>>) {
    let mut rows = Vec::with_capacity(entries.len());
    let mut submenus = Vec::new();
    let open_closers: Rc<[(&'static str, SubmenuToggle<S>)]> = entries
        .iter()
        .filter_map(|entry| match entry {
            TitlebarMenuEntry::Submenu {
                id,
                enabled: true,
                open: true,
                on_open,
                ..
            } => Some((*id, Rc::clone(on_open))),
            _ => None,
        })
        .collect();

    for (idx, entry) in entries.into_iter().enumerate() {
        match entry {
            TitlebarMenuEntry::Separator => {
                rows.push(menu_separator(format!("{sep_prefix}{idx}")));
            }
            TitlebarMenuEntry::Item {
                id,
                label,
                enabled,
                checked,
                shortcut,
                on_select,
            } => {
                let closers = Rc::clone(&open_closers);
                rows.push(build_item_row(
                    id,
                    &label,
                    enabled,
                    checked,
                    shortcut,
                    false,
                    false,
                    Some(on_select),
                    move |s: &mut S, inside: bool, tx: &mut Tx| {
                        if inside {
                            close_other_submenus(&closers, None, s, tx);
                        }
                    },
                ));
            }
            TitlebarMenuEntry::Submenu {
                id,
                label,
                enabled,
                open,
                on_open,
                items,
            } => {
                let hover_open = Rc::clone(&on_open);
                let click_open = Rc::clone(&on_open);
                let key_open = Rc::clone(&on_open);
                let hover_closers = Rc::clone(&open_closers);
                let first_sub_id = first_enabled_id(&items);
                let click_first = first_sub_id;
                let mut item = build_item_row(
                    id,
                    &label,
                    enabled,
                    None,
                    None,
                    true,
                    open,
                    None,
                    move |s: &mut S, inside: bool, tx: &mut Tx| {
                        if inside && enabled {
                            close_other_submenus(&hover_closers, Some(id), s, tx);
                            if !open {
                                hover_open(s, true, tx);
                            }
                        }
                    },
                );
                if enabled {
                    let click_closers = Rc::clone(&open_closers);
                    let key_closers = Rc::clone(&open_closers);
                    item = item
                        .on_press(move |s: &mut S, tx: &mut Tx| {
                            close_other_submenus(&click_closers, Some(id), s, tx);
                            click_open(s, true, tx);
                            if let Some(first) = click_first {
                                tx.focus(first, false);
                            }
                        })
                        .on_key(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
                            if ev.mods != Mods::default() {
                                return false;
                            }
                            let rtl = tx.key_direction() == rune::Direction::Rtl;
                            let open_key = if rtl { Key::Left } else { Key::Right };
                            let close_key = if rtl { Key::Right } else { Key::Left };
                            let activate = ev.key == Key::Enter
                                || matches!(&ev.key, Key::Text(ch) if ch == " ");
                            if ev.key == open_key || activate {
                                if !tx.key_repeat() {
                                    close_other_submenus(&key_closers, Some(id), s, tx);
                                    key_open(s, true, tx);
                                    if let Some(first) = first_sub_id {
                                        tx.focus(first, true);
                                    }
                                }
                                true
                            } else if ev.key == close_key && open {
                                if !tx.key_repeat() {
                                    key_open(s, false, tx);
                                }
                                true
                            } else {
                                false
                            }
                        });
                }
                rows.push(item);
                if enabled && open {
                    submenus.push((id, label, on_open, items));
                }
            }
        }
    }
    (rows, submenus)
}

fn mount_submenus<S: 'static>(submenus: Vec<OpenSubmenu<S>>, dark: bool, layer: &mut Vec<El>) {
    let t = tokens(dark);
    for (sub_anchor, sub_label, sub_toggle, sub_items) in submenus {
        let sep_prefix = format!("titlebar-sub-{sub_anchor}-sep-");
        let (sub_rows, nested) = build_menu_rows(sub_items, &sep_prefix);
        let esc_toggle = Rc::clone(&sub_toggle);
        let key_toggle = sub_toggle;
        let sub_surface = escape_dismiss_tx(
            overlay_chrome(
                Listbox::new(format!("titlebar-submenu-{sub_anchor}"))
                    .as_menu()
                    .label(sub_label)
                    .build()
                    .focus_return(sub_anchor)
                    .min_w(SUBMENU_MIN_WIDTH)
                    .py(t.space(Space::Xxs).px())
                    .on_press(|_: &mut S| {})
                    .on_key(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
                        if ev.mods != Mods::default() {
                            return false;
                        }
                        let rtl = tx.key_direction() == rune::Direction::Rtl;
                        let close_key = if rtl { Key::Right } else { Key::Left };
                        if ev.key == close_key {
                            if !tx.key_repeat() {
                                key_toggle(s, false, tx);
                                tx.focus(sub_anchor, true);
                            }
                            true
                        } else {
                            false
                        }
                    })
                    .children(sub_rows),
                dark,
                PopoverBorder::Base,
                false,
            ),
            move |s: &mut S, tx: &mut Tx| {
                esc_toggle(s, false, tx);
                tx.focus(sub_anchor, true);
            },
        );
        layer.push(anchor_surface(
            sub_surface,
            sub_anchor,
            Placement::RightStart,
            crate::tokens::POPOVER_ATTACHED_GAP,
            None,
            PopoverElevation::Panel,
            PopoverTransition::FadeOut,
        ));
        mount_submenus(nested, dark, layer);
    }
}

/// Anchored in-window titlebar dropdown menu with recursive nested submenu support.
#[allow(clippy::too_many_arguments)]
pub fn titlebar_menu_popover<S: 'static>(
    anchor: &'static str,
    return_focus: &str,
    label: &str,
    entries: Vec<TitlebarMenuEntry<S>>,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    on_nav: impl Fn(&mut S, bool, &mut Tx) + 'static,
    layer: &mut Vec<El>,
) {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let (rows, submenus) = build_menu_rows(entries, "titlebar-sep-");

    rune_kit::Menu::new(anchor)
        .open(true)
        .modal(false)
        .standard()
        .label(label)
        .focus_return(return_focus)
        .gutter(crate::tokens::POPOVER_ATTACHED_GAP)
        .min_width(MENU_MIN_WIDTH)
        .surface_fill(t.color("surface-overlay"))
        .inner_border(1.0)
        .border_color(t.color("border-base"))
        .padding(0.0)
        .custom(rune::col().py(t.space(Space::Xxs).px()).children(rows))
        .on_close_tx(dismiss)
        .build_overlay(&k, layer);

    // The top-level menu has only custom rows. Its sibling submenus mount below.
    let surface = layer
        .pop()
        .expect("open menu surface")
        .key("titlebar-menu-popover")
        .focusable(true)
        .tab_index(-1)
        .chain_on_key(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
            if ev.mods != Mods::default() {
                return false;
            }
            match ev.key {
                Key::Left => {
                    let rtl = tx.key_direction() == rune::Direction::Rtl;
                    on_nav(s, rtl, tx);
                    true
                }
                Key::Right => {
                    let rtl = tx.key_direction() == rune::Direction::Rtl;
                    on_nav(s, !rtl, tx);
                    true
                }
                _ => false,
            }
        });
    layer.push(surface);

    mount_submenus(submenus, dark, layer);
}

fn menu_separator(key: String) -> El {
    let t = tokens(layout::dark());
    crate::primitives::horizontal_divider()
        .key(key)
        .my(t.space(Space::Xxs).px())
        .a11y_hidden()
}

#[allow(clippy::too_many_arguments)]
fn build_item_row<S: 'static>(
    id: &'static str,
    label: &str,
    enabled: bool,
    checked: Option<bool>,
    shortcut: Option<String>,
    has_submenu: bool,
    submenu_open: bool,
    on_select: Option<MenuAction<S>>,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let mut entry = MenuItem::new(id, label).disabled(!enabled);
    if let Some(checked) = checked {
        entry = entry.checked(checked);
    }
    let ink = if enabled {
        t.color("text-primary")
    } else {
        t.color("text-muted")
    };
    let check_slot = el()
        .w(CHECK_SLOT_WIDTH)
        .h(CHECK_SLOT_WIDTH)
        .center()
        .a11y_hidden()
        .children(
            checked
                .filter(|&c| c)
                .map(|_| rune::icon(k.glyph.check, 12.0).color(t.color("accent-primary"))),
        );
    let mut item = row()
        .w_full()
        .min_h(ITEM_HEIGHT)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .items_center()
        .gap(t.space(Space::Xs).px())
        .aria_disabled(!enabled)
        .no_focus_ring()
        .child(check_slot)
        .child(
            text(label)
                .font(t.text(TextRole::Small))
                .color(ink)
                .grow(1.0)
                .shrink()
                .truncate()
                .a11y_hidden(),
        );
    if let Some(hint) = shortcut.filter(|s| !s.trim().is_empty()) {
        entry = entry.shortcut(&hint);
        item = item.child(
            crate::primitives::keybind_hint(&hint)
                .key("shortcut")
                .ml(t.space(Space::Md).px())
                .a11y_hidden(),
        );
    }
    if has_submenu {
        entry = entry.expanded(submenu_open).has_popup(rune::HasPopup::Menu);
        item = item.child(
            rune::icon(&icons::FORWARD, 12.0)
                .color(t.color("text-muted"))
                .mirror_in_rtl()
                .a11y_hidden(),
        );
    }
    if submenu_open {
        item = item.fill(t.color("menu-item-hover-bg"));
    }
    if !enabled {
        item = item.opacity(t.metric("actionMenuDisabled", "opacity").px());
    } else {
        item = item
            .cursor(rune::Cursor::Pointer)
            .hover(t.color("menu-item-hover-bg"))
            .focus_highlight(t.color("menu-item-hover-bg"))
            .on_hover_change(on_hover);
        if let Some(action) = on_select {
            let press = action.clone();
            item = item
                .on_press(move |s: &mut S, tx: &mut Tx| press(s, tx))
                .on_key(crate::primitives::enter_or_space_action(action));
        }
    }
    entry.visual(item).build_menu_item(id.to_owned(), false)
}

#[cfg(test)]
#[path = "titlebar_menu_tests.rs"]
mod tests;
