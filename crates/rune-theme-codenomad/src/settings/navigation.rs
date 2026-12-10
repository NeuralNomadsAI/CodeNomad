use super::{blend, icons, settings_kit};
use crate::{
    Space,
    layout::{self, Layout},
    tokens,
};
use rune::{El, el, row, text};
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
    let mut button = crate::icon_button::IconButton::action(glyph, label)
        .help(help)
        .control_size(if touch {
            rune_kit::ControlSize::Regular
        } else {
            rune_kit::ControlSize::Small
        })
        .activate_on_space(false)
        .on_press_tx(press)
        .build();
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

    let items: Vec<(&'static str, &'static str, bool)> = sections.into_iter().collect();
    let keys: Vec<&'static str> = items.iter().map(|(k, _, _)| *k).collect();
    let options: Vec<crate::select::SelectOption> = items
        .into_iter()
        .map(|(key, label, _)| {
            crate::select::SelectOption::new(key, label)
                .key(key)
                .leading(
                    rune::icon(icons::section_icon(key), 16.0)
                        .color(accent)
                        .a11y_hidden(),
                )
        })
        .collect();
    let trigger = crate::select::Select::options("settings-section-picker", options)
        .trigger_key("settings-section-picker-trigger")
        .popover_key("settings-section-picker-popover")
        .list_key("settings-section-picker-list")
        .label(nav_label)
        .leading(
            rune::icon(icons::section_icon(current_key), 16.0)
                .color(accent)
                .a11y_hidden(),
        )
        .current(Some(current_key))
        .current_label(Some(current_label))
        .grow(1.0)
        .height(control_h)
        .row_height(if touch { 44.0 } else { 36.0 })
        .menu_width(280.0)
        .menu_max_height(440.0)
        .open(open)
        .anchor_bounds(anchor_bounds)
        .on_toggle_tx(on_toggle)
        .on_close_tx(on_close_picker)
        .on_choose_index(move |s, index, _, tx| {
            if let Some(&key) = keys.get(index) {
                on_select(s, key, tx);
            }
        })
        .build(layers);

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
        .child({
            let mut close = crate::window_control::close_button(
                crate::window_control::CloseKind::Window,
                close_label,
                on_close_window,
            )
            .key("settings-close");
            if touch {
                close = close.size(control_h, control_h);
            }
            close
        })
}
