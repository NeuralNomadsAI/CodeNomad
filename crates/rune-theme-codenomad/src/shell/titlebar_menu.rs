//! In-window dropdown menus for the Windows desktop titlebar.
//!
//! Rune Kit's non-modal menu keeps adjacent triggers hoverable and consumes outside presses.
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
    headless::{Listbox, MenuItem, anchor_trigger, trigger_key},
};
use std::rc::Rc;

const MENU_MIN_WIDTH: f32 = 220.0;
const SUBMENU_MIN_WIDTH: f32 = 160.0;
const ITEM_HEIGHT: f32 = 28.0;
const CHECK_SLOT_WIDTH: f32 = 16.0;

pub type MenuAction<S> = Rc<dyn Fn(&mut S, &mut Tx)>;
pub type SubmenuToggle<S> = Rc<dyn Fn(&mut S, bool, &mut Tx)>;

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
    // The host chooses each trigger's tab index, including the compact button.
    Listbox::new("titlebar-menubar")
        .as_menubar()
        .focus_group(false)
        .label(label)
        .build()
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
        .build_menu_item_unkeyed(false)
        .tab_index(if skip_tab { -1 } else { 0 });
    anchor_trigger(trigger_key(key), Some(button))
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
    let btn = btn
        .key(key)
        .on_press_tx(activate)
        .build()
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            t.metric("windowIconFocus", "outlineOffset").px(),
            t.color("focus-ring-color"),
        )
        .on_hover_change(on_hover);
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
    let button = crate::icon_button::IconButton::disclosure(&icons::MORE_HORIZONTAL, label, active)
        .profile(crate::icon_button::IconButtonProfile::Compact)
        .size(size)
        .key(key)
        .no_help()
        .on_press_tx(activate)
        .build();
    menu_trigger(key, label, active, skip_tab, button)
}

/// Anchored in-window titlebar dropdown menu with optional nested submenu support.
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
    let mut rows = Vec::with_capacity(entries.len());
    let mut submenus: Vec<(
        &'static str,
        String,
        SubmenuToggle<S>,
        Vec<TitlebarMenuEntry<S>>,
    )> = Vec::new();
    let close_sub: Option<SubmenuToggle<S>> = entries.iter().find_map(|entry| {
        if let TitlebarMenuEntry::Submenu { on_open, .. } = entry {
            Some(on_open.clone())
        } else {
            None
        }
    });
    for (idx, entry) in entries.into_iter().enumerate() {
        match entry {
            TitlebarMenuEntry::Separator => {
                rows.push(menu_separator(format!("titlebar-sep-{idx}")));
            }
            TitlebarMenuEntry::Item {
                id,
                label,
                enabled,
                checked,
                shortcut,
                on_select,
            } => {
                let close_other = close_sub.clone();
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
                        if inside && let Some(close) = &close_other {
                            close(s, false, tx);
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
                let hover_open = on_open.clone();
                let click_open = on_open.clone();
                let key_open = on_open.clone();
                let first_sub_id = items.iter().find_map(|sub| match sub {
                    TitlebarMenuEntry::Item {
                        id, enabled: true, ..
                    } => Some(*id),
                    _ => None,
                });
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
                            hover_open(s, true, tx);
                        }
                    },
                );
                if enabled {
                    item = item
                        .on_press(move |s: &mut S, tx: &mut Tx| {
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

    for (sub_anchor, sub_label, sub_toggle, sub_items) in submenus {
        let mut sub_rows = Vec::with_capacity(sub_items.len());
        for (idx, entry) in sub_items.into_iter().enumerate() {
            if let TitlebarMenuEntry::Item {
                id,
                label,
                enabled,
                checked,
                shortcut,
                on_select,
            } = entry
            {
                sub_rows.push(build_item_row(
                    id,
                    &label,
                    enabled,
                    checked,
                    shortcut,
                    false,
                    false,
                    Some(on_select),
                    |_: &mut S, _, _| {},
                ));
            } else if matches!(entry, TitlebarMenuEntry::Separator) {
                sub_rows.push(menu_separator(format!("titlebar-sub-sep-{idx}")));
            }
        }
        let sub_surface = overlay_chrome(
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
                    if ev.key == close_key || ev.key == Key::Escape {
                        sub_toggle(s, false, tx);
                        tx.focus(sub_anchor, true);
                        true
                    } else {
                        false
                    }
                })
                .children(sub_rows),
            dark,
            PopoverBorder::Base,
            false,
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
    }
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
        item = item.opacity(0.45);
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
mod tests {
    use super::*;
    use rune::{Direction, Env, Runtime, col};

    #[derive(Default)]
    struct MenuApp {
        sub_open: bool,
        selected: usize,
        nav_dirs: Vec<bool>,
    }

    #[test]
    fn titlebar_menu_rtl_arrows_and_space_activation() {
        let mut rt = Runtime::new(
            MenuApp::default(),
            |s, cx| {
                layout::render(cx, |_| {
                    let mut layers = Vec::new();
                    let entries = vec![
                        TitlebarMenuEntry::Item {
                            id: "item-act",
                            label: "Action".into(),
                            enabled: true,
                            checked: None,
                            shortcut: None,
                            on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                        },
                        TitlebarMenuEntry::Submenu {
                            id: "item-sub",
                            label: "More".into(),
                            enabled: true,
                            open: s.sub_open,
                            on_open: Rc::new(|s: &mut MenuApp, open, _| s.sub_open = open),
                            items: vec![TitlebarMenuEntry::Item {
                                id: "sub-first",
                                label: "Nested".into(),
                                enabled: true,
                                checked: None,
                                shortcut: None,
                                on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 10),
                            }],
                        },
                    ];
                    titlebar_menu_popover(
                        "menu-anchor",
                        "menu-anchor",
                        "File",
                        entries,
                        |_: &mut MenuApp, _| {},
                        |s: &mut MenuApp, forward, _| s.nav_dirs.push(forward),
                        &mut layers,
                    );
                    let mut root =
                        col()
                            .w(400.0)
                            .h(300.0)
                            .dir(Direction::Rtl)
                            .child(anchor_trigger(
                                trigger_key("menu-anchor"),
                                Some(el().key("menu-anchor").size(40.0, 24.0).focusable(true)),
                            ));
                    for layer in layers {
                        root = root.child(layer);
                    }
                    root
                })
            },
            (400.0, 300.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        // Space activates regular menu item.
        rt.update(|_, tx| tx.focus("item-act", true));
        rt.frame(0.016);
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.selected, 1, "Space must activate menu item");

        // In RTL, Left on a non-submenu item navigates to next menu (forward = true).
        rt.key(KeyEvent {
            key: Key::Left,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.nav_dirs, vec![true]);

        let focused_key = |rt: &mut Runtime<MenuApp>| -> Option<String> {
            let mut out = None;
            rt.update(|_, tx| out = tx.focused().map(str::to_owned));
            out
        };

        // In RTL, Left on submenu item opens the submenu and focuses first child; Right closes it.
        rt.update(|_, tx| tx.focus("item-sub", true));
        rt.frame(0.016);
        rt.key(KeyEvent {
            key: Key::Left,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert!(rt.state.sub_open, "Left in RTL must open submenu");
        assert_eq!(focused_key(&mut rt).as_deref(), Some("sub-first"));

        rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert!(!rt.state.sub_open, "Right in RTL must close submenu");
        assert_eq!(focused_key(&mut rt).as_deref(), Some("item-sub"));
    }

    #[test]
    fn titlebar_submenu_enter_and_space_open_with_visible_keyboard_focus() {
        let mut rt = Runtime::new(
            MenuApp::default(),
            |s, cx| {
                layout::render(cx, |_| {
                    let mut layers = Vec::new();
                    let entries = vec![TitlebarMenuEntry::Submenu {
                        id: "item-sub",
                        label: "More".into(),
                        enabled: true,
                        open: s.sub_open,
                        on_open: Rc::new(|s: &mut MenuApp, open, _| s.sub_open = open),
                        items: vec![TitlebarMenuEntry::Item {
                            id: "sub-first",
                            label: "Nested".into(),
                            enabled: true,
                            checked: None,
                            shortcut: None,
                            on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                        }],
                    }];
                    titlebar_menu_popover(
                        "menu-anchor",
                        "menu-anchor",
                        "File",
                        entries,
                        |_: &mut MenuApp, _| {},
                        |s: &mut MenuApp, forward, _| s.nav_dirs.push(forward),
                        &mut layers,
                    );
                    let mut root = col().w(400.0).h(300.0).child(anchor_trigger(
                        trigger_key("menu-anchor"),
                        Some(el().key("menu-anchor").size(40.0, 24.0).focusable(true)),
                    ));
                    for layer in layers {
                        root = root.child(layer);
                    }
                    root
                })
            },
            (400.0, 300.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let focus_state = |rt: &mut Runtime<MenuApp>| -> (Option<String>, bool) {
            let mut key = None;
            let mut visible = false;
            rt.update(|_, tx| {
                key = tx.focused().map(str::to_owned);
                visible = tx.focus_visible();
            });
            (key, visible)
        };

        for (initial_visible, trigger_key, label) in [
            (false, Key::Enter, "Enter after pointer focus"),
            (true, Key::Enter, "Enter after keyboard focus"),
            (false, Key::Text(" ".into()), "Space after pointer focus"),
            (true, Key::Text(" ".into()), "Space after keyboard focus"),
        ] {
            rt.update(|s, tx| {
                s.sub_open = false;
                tx.focus("item-sub", initial_visible);
            });
            rt.frame(0.016);
            let ev = KeyEvent {
                key: trigger_key,
                mods: Mods::default(),
            };
            rt.key(ev.clone());
            rt.key_up(ev);
            rt.frame(0.016);
            rt.frame(0.016);
            assert!(rt.state.sub_open, "{label} must open submenu");
            let (focused, visible) = focus_state(&mut rt);
            assert_eq!(
                focused.as_deref(),
                Some("sub-first"),
                "{label} must focus first submenu item"
            );
            assert!(
                visible,
                "{label} must show visible keyboard focus highlight on first submenu item"
            );
        }
    }

    #[test]
    fn titlebar_menu_adopts_kit_divider_and_keybind_shortcut_semantics() {
        fn find_a11y<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
            if node.get("key").and_then(serde_json::Value::as_str) == Some(key) {
                return Some(node);
            }
            node.get("children")
                .and_then(serde_json::Value::as_array)?
                .iter()
                .find_map(|child| find_a11y(child, key))
        }

        let mut rt = Runtime::new(
            MenuApp::default(),
            |_, cx| {
                layout::render(cx, |_| {
                    let mut layers = Vec::new();
                    let entries = vec![
                        TitlebarMenuEntry::Item {
                            id: "item-cmd",
                            label: "Command Palette".into(),
                            enabled: true,
                            checked: None,
                            shortcut: Some("Ctrl+Shift+P".into()),
                            on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                        },
                        TitlebarMenuEntry::Separator,
                        TitlebarMenuEntry::Item {
                            id: "item-quit",
                            label: "Quit".into(),
                            enabled: true,
                            checked: None,
                            shortcut: None,
                            on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                        },
                    ];
                    titlebar_menu_popover(
                        "menu-anchor",
                        "menu-anchor",
                        "File",
                        entries,
                        |_: &mut MenuApp, _| {},
                        |_: &mut MenuApp, _, _| {},
                        &mut layers,
                    );
                    let mut root = col().w(400.0).h(300.0).child(anchor_trigger(
                        trigger_key("menu-anchor"),
                        Some(el().key("menu-anchor").size(40.0, 24.0).focusable(true)),
                    ));
                    for layer in layers {
                        root = root.child(layer);
                    }
                    root
                })
            },
            (400.0, 300.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();

        let sep = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("titlebar-sep-1"))
            .expect("menu separator present");
        assert_eq!(sep.role, "separator");

        let shortcut = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("shortcut"))
            .expect("keybind shortcut child present");
        assert_eq!(shortcut.role, "group");
        assert_eq!(shortcut.label.as_deref(), Some("Ctrl+Shift+P"));

        let a11y = rt.accessibility_json();
        assert!(
            find_a11y(&a11y, "titlebar-sep-1").is_none(),
            "decorative menu separator must stay hidden from AT"
        );
        let item_node = find_a11y(&a11y, "item-cmd").expect("menu item in AT tree");
        assert_eq!(
            item_node
                .get("shortcut")
                .and_then(serde_json::Value::as_str),
            Some("Ctrl+Shift+P")
        );
    }

    #[test]
    fn titlebar_submenu_returns_focus_to_parent_item_on_unmount() {
        let mut rt = Runtime::new(
            MenuApp {
                sub_open: true,
                ..MenuApp::default()
            },
            |s, cx| {
                layout::render(cx, |_| {
                    let mut layers = Vec::new();
                    let entries = vec![TitlebarMenuEntry::Submenu {
                        id: "item-sub",
                        label: "More".into(),
                        enabled: true,
                        open: s.sub_open,
                        on_open: Rc::new(|s: &mut MenuApp, open, _| s.sub_open = open),
                        items: vec![TitlebarMenuEntry::Item {
                            id: "sub-first",
                            label: "Nested".into(),
                            enabled: true,
                            checked: None,
                            shortcut: None,
                            on_select: Rc::new(|s: &mut MenuApp, _| s.selected += 1),
                        }],
                    }];
                    titlebar_menu_popover(
                        "menu-anchor",
                        "menu-anchor",
                        "File",
                        entries,
                        |_: &mut MenuApp, _| {},
                        |_: &mut MenuApp, _, _| {},
                        &mut layers,
                    );
                    let mut root = col().w(400.0).h(300.0).child(anchor_trigger(
                        trigger_key("menu-anchor"),
                        Some(el().key("menu-anchor").size(40.0, 24.0).focusable(true)),
                    ));
                    for layer in layers {
                        root = root.child(layer);
                    }
                    root
                })
            },
            (400.0, 300.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("sub-first", true));
        rt.frame(0.016);

        rt.update(|s, _| s.sub_open = false);
        rt.frame(0.016);
        let mut focused = None;
        rt.update(|_, tx| focused = tx.focused().map(str::to_owned));
        assert_eq!(focused.as_deref(), Some("item-sub"));
    }
}
