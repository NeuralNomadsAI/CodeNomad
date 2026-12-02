use super::{blend, icons, settings_kit};
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, col, el, row, text};
use rune_kit::{Sidebar, SidebarRow};

pub fn nav<S: 'static>(
    title: &str,
    label: &str,
    sections: impl IntoIterator<Item = (&'static str, &'static str, bool)>,
    select: impl Fn(&mut S, &'static str) + Clone + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = settings_kit(dark);
    let header = row()
        .full_width()
        .center_y()
        .h(40.0)
        .fill(t.color("surface-chrome"))
        .px(t.space(Space::Md).px())
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(
            el().size(24.0, 24.0)
                .center()
                .fill(t.color("surface-control"))
                .a11y_hidden()
                .child(
                    rune::icon(&crate::shell::icons::SETTINGS, 18.0)
                        .color(t.color("text-secondary")),
                ),
        )
        .child(
            text(title)
                .role("heading")
                .font(
                    rune::TextStyle::new(
                        t.number("font-size-sm").px(),
                        t.number("font-weight-medium").px(),
                    )
                    .lh(18.0),
                )
                .color(t.color("text-primary")),
        );
    let mut sidebar = Sidebar::new()
        .inset(t.space(Space::Sm).px())
        .header(header)
        .label(label);
    for (key, label, selected) in sections {
        let select = select.clone();
        sidebar = sidebar.child(
            SidebarRow::new(label)
                .icon(icons::section_icon(key))
                .height(38.0)
                .selected(selected)
                .on_select(move |s, _| select(s, key))
                .build(&kit)
                .key(key),
        );
    }
    sidebar.build(&kit)
}

pub(super) fn header_icon_button<S: 'static>(
    glyph: &'static rune::Icon,
    label: &str,
    help: &str,
    touch: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let action = std::rc::Rc::new(press);
    let click = action.clone();
    let mut button = rune_kit::IconButton::new(glyph)
        .variant(rune_kit::IconButtonVariant::GhostMuted)
        .control_size(if touch {
            rune_kit::ControlSize::Regular
        } else {
            rune_kit::ControlSize::Small
        })
        .label(label)
        .help(help)
        .on_press_tx(move |s, tx| click(s, tx))
        .build(&crate::kit(layout::dark()))
        .on_key(layout::enter_action(action));
    if touch {
        button = button.min_w(44.0).min_h(44.0);
    }
    button
}

/// D12 compact mobile header bar (< 600 pt): `[gear] [section picker with icons] [×]`.
#[allow(clippy::too_many_arguments)]
pub fn compact_bar<S: 'static>(
    nav_label: &str,
    current_key: &'static str,
    current_label: &str,
    open: bool,
    sections: impl IntoIterator<Item = (&'static str, &'static str, bool)>,
    close_label: &str,
    touch: bool,
    layers: &mut Vec<El>,
    on_toggle: impl Fn(&mut S, &mut rune::Tx) + Clone + 'static,
    on_close_picker: impl Fn(&mut S, &mut rune::Tx) + Clone + 'static,
    on_select: impl Fn(&mut S, &'static str, &mut rune::Tx) + Clone + 'static,
    on_close_window: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    compact_bar_in(
        nav_label,
        current_key,
        current_label,
        open,
        sections,
        close_label,
        touch,
        None,
        layers,
        on_toggle,
        on_close_picker,
        on_select,
        on_close_window,
    )
}

/// Compact mobile header bar whose section picker stays within an explicit anchor boundary
/// (for example the safe-area-inset embedded Settings frame on Android).
#[allow(clippy::too_many_arguments)]
pub fn compact_bar_in<S: 'static>(
    nav_label: &str,
    current_key: &'static str,
    current_label: &str,
    open: bool,
    sections: impl IntoIterator<Item = (&'static str, &'static str, bool)>,
    close_label: &str,
    touch: bool,
    anchor_bounds: Option<&str>,
    layers: &mut Vec<El>,
    on_toggle: impl Fn(&mut S, &mut rune::Tx) + Clone + 'static,
    on_close_picker: impl Fn(&mut S, &mut rune::Tx) + Clone + 'static,
    on_select: impl Fn(&mut S, &'static str, &mut rune::Tx) + Clone + 'static,
    on_close_window: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let accent = t.color("accent-primary");
    let bar_h = if touch { 56.0 } else { 52.0 };
    let control_h = if touch { 44.0 } else { 40.0 };
    let badge_fill = blend(
        accent,
        t.color("surface-inset"),
        if dark { 0.04 } else { 0.12 },
    );
    let gear_badge = el()
        .key("settings-compact-icon")
        .size(control_h, control_h)
        .center()
        .fill(badge_fill)
        .border(1.0, t.color("border-base"))
        .a11y_hidden()
        .child(rune::icon(&crate::shell::icons::SETTINGS, 18.0).color(accent));

    let toggle_click = on_toggle.clone();
    let toggle_key = on_toggle;
    let mut trigger_inner = row()
        .key("settings-section-picker-trigger")
        .role("combobox")
        .label(nav_label)
        .a11y_value(current_label)
        .has_popup(rune::HasPopup::Listbox)
        .expanded(open)
        .focusable(true)
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .h(control_h)
        .px(t.space(Space::Sm).px())
        .separate(Space::Sm)
        .center_y()
        .fill(t.color("surface-control"))
        .hover(t.color("surface-hover"))
        .border(1.0, t.color("border-base"))
        .child(
            rune::icon(icons::section_icon(current_key), 16.0)
                .color(accent)
                .a11y_hidden(),
        )
        .child(
            text(current_label)
                .text_role(TextRole::Body)
                .color(t.color("text-primary"))
                .grow(1.0)
                .shrink()
                .truncate()
                .a11y_hidden(),
        )
        .child(crate::disclosure::selector_chevron(open, 12.0).color(t.color("text-muted")))
        .on_press_tx(move |s, tx| toggle_click(s, tx))
        .on_key(move |s, event, tx| {
            if event.mods != rune::Mods::default() {
                return false;
            }
            match event.key {
                rune::Key::Enter | rune::Key::Down | rune::Key::Up => {
                    if !tx.key_repeat() {
                        toggle_key(s, tx);
                    }
                    true
                }
                rune::Key::Text(ref ch) if ch == " " => {
                    if !tx.key_repeat() {
                        toggle_key(s, tx);
                    }
                    true
                }
                _ => false,
            }
        });
    if open {
        trigger_inner = trigger_inner.controls("settings-section-picker-list");
    }
    let trigger = trigger_inner.focus_ring(2.0, 2.0, kit.c.border_focus);

    if open {
        let items: Vec<_> = sections.into_iter().collect();
        let keys: Vec<&'static str> = items.iter().map(|(k, _, _)| *k).collect();
        let row_h = if touch { 44.0 } else { 36.0 };
        let mut list = col()
            .key("settings-section-picker-list")
            .role("listbox")
            .label(nav_label)
            .focus_group()
            .full_width()
            .min_w(0.0)
            .pad(Space::Xs)
            .separate(Space::Xxs);
        for (key, label, selected) in items {
            let select = on_select.clone();
            let select_key = on_select.clone();
            let fill = if selected {
                t.color("menu-item-selected-bg")
            } else {
                rune::Color::TRANSPARENT
            };
            let item = row()
                .key(key)
                .role("option")
                .label(label)
                .focus_selected(selected)
                .focusable(true)
                .full_width()
                .min_w(0.0)
                .h(row_h)
                .px(t.space(Space::Sm).px())
                .separate(Space::Sm)
                .center_y()
                .fill(fill)
                .hover(t.color("menu-item-hover-bg"))
                .child(
                    rune::icon(icons::section_icon(key), 16.0)
                        .color(accent)
                        .a11y_hidden(),
                )
                .child(
                    text(label)
                        .text_role(TextRole::Body)
                        .color(t.color("text-primary"))
                        .grow(1.0)
                        .shrink()
                        .truncate()
                        .a11y_hidden(),
                )
                .on_press_tx(move |s, tx| select(s, key, tx))
                .on_key(move |s, event, tx| {
                    if event.mods != rune::Mods::default() {
                        return false;
                    }
                    match event.key {
                        rune::Key::Enter => {
                            if !tx.key_repeat() {
                                select_key(s, key, tx);
                            }
                            true
                        }
                        rune::Key::Text(ref ch) if ch == " " => {
                            if !tx.key_repeat() {
                                select_key(s, key, tx);
                            }
                            true
                        }
                        _ => false,
                    }
                });
            list = list.child(item.focus_ring(1.0, 0.0, kit.c.border_focus));
        }
        let close_keys = on_close_picker.clone();
        let close_modal = on_close_picker;
        let popover = col()
            .key("settings-section-picker-popover")
            .w(280.0)
            .min_h(0.0)
            .shrink()
            .max_h(440.0)
            .fill(t.color("surface-overlay"))
            .border(1.0, t.color("border-base"))
            .child(rune_kit::popover::fit_scroll(list))
            .focus_return("settings-section-picker-trigger")
            .modal_tx(true, move |s, tx| close_modal(s, tx))
            .modal_click_outside(true)
            .on_key(move |s, event, tx| {
                if event.mods != rune::Mods::default() {
                    return false;
                }
                if event.key == rune::Key::Escape {
                    close_keys(s, tx);
                    tx.focus("settings-section-picker-trigger", true);
                    return true;
                }
                if keys.is_empty() {
                    return false;
                }
                let current = tx
                    .focused()
                    .and_then(|focused| keys.iter().position(|k| *k == focused));
                let next = match event.key {
                    rune::Key::Down => Some(current.map_or(0, |i| (i + 1) % keys.len())),
                    rune::Key::Up => {
                        Some(current.map_or(keys.len() - 1, |i| (i + keys.len() - 1) % keys.len()))
                    }
                    rune::Key::Home => Some(0),
                    rune::Key::End => Some(keys.len() - 1),
                    _ => None,
                };
                if let Some(index) = next {
                    tx.focus(keys[index], true);
                    return true;
                }
                false
            });
        let anchored = rune_kit::popover::anchored(
            kit,
            popover,
            "settings-section-picker-trigger",
            rune_kit::Placement::BottomStart,
            t.popover_gap(),
        );
        layers.push(match anchor_bounds {
            Some(bounds) => anchored.anchored_in(bounds),
            None => anchored,
        });
    }

    row()
        .key("settings-compact-bar")
        .full_width()
        .min_w(0.0)
        .center_y()
        .h(bar_h)
        .fill(t.color("surface-chrome"))
        .px(t.space(Space::Sm).px())
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(gear_badge)
        .child(trigger)
        .child(
            header_icon_button(
                &crate::window_control::CLOSE,
                close_label,
                close_label,
                touch,
                on_close_window,
            )
            .key("settings-close"),
        )
}
