//! Shared popup and picker listbox chrome, ARIA wiring, and option row helpers built on
//! `rune_kit::headless::{Dismiss, Listbox, ListboxItem}`, `rune_kit::popover`, and
//! [`crate::shell::popover`].
//!
//! Verified `rune-kit` (`51bc5b5`) gaps preventing full styled `PopupList` / `PopupItem` drop-in:
//! - `rune-kit-core/src/overlays/popup_list.rs:280-281,303,389-421`: `PopupListCore::build_list`
//!   forces fixed-height `virtual_rows` (`Kit::popup_row_metrics().height`) and single-line
//!   horizontal `label | description` rows; CodeNomad pickers require variable-height / two-line
//!   stacked rows (`min_h` 40/52/59 px, wrapped descriptions) and interleaved non-option section
//!   headings, dividers, and error/retry blocks.
//! - `rune-kit-core/src/overlays/popup_list.rs:361-365,372,377-382` and
//!   `rune-kit-core/src/overlays/popover.rs:183-193`: `PopupList::build` provides no header,
//!   embedded search field, or footer slots, hardcodes `raised_with` (`surface_raised`, half-alpha
//!   border, `elevation.md`) and `Transition::scale_anchor(0.96, ...)`, and omits per-surface
//!   `on_key_preview` / `on_focus_within_change` / `focus_return` hooks.
//! - `rune-kit-core/src/overlays/popup_list.rs:289-293,312-343,397-400,422-441`: row highlight
//!   uses `k.c.hover` only (no distinct `menu-item-selected-bg` vs `menu-item-hover-bg` or
//!   committed-selected vs highlighted states), nests `trailing` inside `role="option"` (blocking
//!   sibling interactive buttons such as favorite stars and worktree row actions), and hardcodes
//!   element keys (`{key}-option-{id}`, `"viewport"`, `"empty"`).
//! - `rune-headless/src/listbox.rs:24-26,166-186,412,444-480`: `Listbox::build` keys items as
//!   `{key}-item-{id}`, makes every item focusable, and moves keyboard focus onto items on arrows
//!   (incompatible with external composer/search inputs), and `ListboxItem` has no standalone
//!   non-positioned option builder (only `build_virtual_option` / `build_virtual_option_selected`
//!   which always emit `position_in_set`).

use crate::{
    Length, Space, TextRole,
    layout::{self, Layout},
    list_row::{ListRow, RowActivation, RowFocusRing, RowSelection},
    shell::popover::{
        PopoverBorder, PopoverElevation, PopoverTransition, anchor_surface, overlay_chrome,
    },
    tokens,
};
use rune::{El, Icon, ScrollSpec, TextStyle, Tx, col, icon, text};
use rune_kit::{
    Placement,
    headless::{Dismiss, Listbox, ListboxItem},
    popover,
};

pub(crate) use crate::select::{
    DISABLED_OPTION_OPACITY, empty_row, option_check_slot, option_row_colors, section_heading,
};

/// Wraps `container` in `rune_kit::headless::Listbox` with explicit `key`, `role="listbox"`,
/// accessible `label`, and optional `focus_group`, without attaching focus-stealing roving key
/// handlers when focus remains in an external composer or search input.
pub(crate) fn listbox_container(
    key: impl Into<String>,
    label: &str,
    container: El,
    focus_group: bool,
) -> El {
    Listbox::new(key)
        .label(label)
        .container(container)
        .focus_group(focus_group)
        .emit_orientation(false)
        .build()
}

/// Shared square-cornered `surface-overlay` listbox root with 1 px `border-base` ring.
pub(crate) fn overlay_listbox(key: impl Into<String>, label: &str) -> El {
    overlay_chrome(
        listbox_container(key, label, col(), false),
        layout::dark(),
        PopoverBorder::Base,
        false,
    )
}

/// Shared scrollable `role="listbox"` container built on `rune_kit::headless::Listbox`.
///
/// When `preserve_focus` is true, pointer presses inside the list preserve keyboard focus in the
/// external input (composer, search field, or path bar).
pub(crate) fn scrollable_listbox(
    key: impl Into<String>,
    label: &str,
    max_height: f32,
    pad_y: Option<f32>,
    preserve_focus: bool,
    rows: impl IntoIterator<Item = El>,
) -> El {
    let mut container = col()
        .full_width()
        .min_h(0.0)
        .max_h(max_height)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .children(rows)
        .hover_scrollbar();
    if let Some(py) = pad_y {
        container = container.py(py);
    }
    if preserve_focus {
        container = container.preserve_focus_on_press(true);
    }
    listbox_container(key, label, container, false)
}

/// Bounded `popover::fit_scroll` viewport shared by floating pickers with headers/search bars.
pub(crate) fn fit_scroll_viewport(
    key: &'static str,
    list: El,
    max_height: f32,
    pad: Option<f32>,
) -> El {
    let mut wrap = col()
        .w_full()
        .max_h(max_height)
        .min_h(0.0)
        .shrink()
        .child(popover::fit_scroll(list).key(key).hover_scrollbar());
    if let Some(p) = pad {
        wrap = wrap.padding(p);
    }
    wrap
}

/// Elevates (`PopoverElevation::Floating`) and anchors a picker surface via `shell::popover`.
pub(crate) fn mount_anchored_picker(
    surface: El,
    anchor: &str,
    placement: Placement,
    gap: f32,
    bounds: Option<&str>,
    instant: bool,
    layer: &mut Vec<El>,
) {
    layer.push(anchor_surface(
        surface,
        anchor,
        placement,
        gap,
        bounds,
        PopoverElevation::Floating,
        if instant {
            PopoverTransition::None
        } else {
            PopoverTransition::FadeOut
        },
    ));
}

/// Mounts an anchored outside-press scrim (`headless::Dismiss::outside_only_tx` with
/// `mount_anchored`) plus the floating picker surface via `shell::popover`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn mount_scrim_picker<S: 'static>(
    surface: El,
    scrim_key: &str,
    anchor: &str,
    placement: Placement,
    gap: f32,
    instant: bool,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    layer: &mut Vec<El>,
) {
    let surface =
        Dismiss::outside_only_tx(scrim_key, on_dismiss).mount_anchored(surface, anchor, layer);
    mount_anchored_picker(surface, anchor, placement, gap, None, instant, layer);
}

/// Neutral pill badge shown inline beside picker option titles (e.g. `Subagent`).
pub(crate) fn picker_badge(label: &str, dark: bool) -> El {
    let t = tokens(dark);
    let size = t.number("font-size-xs").px();
    let style = TextStyle::new(size, t.number("font-weight-medium").px())
        .lh((size * t.number("line-height-normal").px()).ceil());
    crate::chip::Chip::new(label)
        .tone(crate::chip::ChipTone::Custom {
            bg: t.color("surface-secondary"),
            fg: t.color("text-muted"),
            border: Some(t.color("border-base")),
        })
        .padding(6.0, 1.0)
        .font(style)
        .hide_inner_text()
        .build_for(dark)
        .a11y_hidden()
}

/// Applies `role="option"` ARIA metadata onto `visual`.
///
/// When `position` is `Some((index, count))`, delegates directly to
/// `rune_kit::headless::ListboxItem::build_virtual_option` so `aria-posinset` / `aria-setsize`
/// stay in sync with the surrounding listbox.
pub(crate) fn option_a11y(
    visual: El,
    label: impl Into<String>,
    description: Option<&str>,
    help: Option<&str>,
    selected: bool,
    disabled: bool,
    position: Option<(usize, usize)>,
) -> El {
    let label = label.into();
    if let Some((index, count)) = position {
        let mut item = ListboxItem::new("", label)
            .disabled(disabled)
            .visual(visual);
        if let Some(desc) = description {
            item = item.description(desc);
        }
        if let Some(tip) = help {
            item = item.help(tip);
        }
        return item.build_virtual_option(index, count, selected);
    }
    let mut el = visual
        .role("option")
        .label(label)
        .disabled(disabled)
        .focus_selected(selected);
    if let Some(desc) = description.filter(|s| !s.trim().is_empty()) {
        el = el.description(desc);
    }
    if let Some(tip) = help.filter(|s| !s.trim().is_empty()) {
        el = el.help(tip);
    }
    el
}

/// Applies `role="option"` ARIA metadata with optional inline badge suffix (`"{name}, {badge}"`).
pub(crate) fn picker_option_a11y(
    visual: El,
    name: &str,
    badge: Option<&str>,
    subtitle: Option<&str>,
    selected: bool,
    disabled: bool,
    position: Option<(usize, usize)>,
) -> El {
    let label = match badge.filter(|s| !s.trim().is_empty()) {
        Some(badge) => format!("{name}, {badge}"),
        None => name.to_owned(),
    };
    option_a11y(visual, label, subtitle, None, selected, disabled, position)
}

/// Shared two-line option row for external-focus palette and browser pickers
/// (`command_palette::command_row`, `directory_browser::folder_row`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn palette_option_row<S: 'static>(
    key: String,
    leading_icon: Option<&'static Icon>,
    label: &str,
    description: Option<&str>,
    accessible_label: String,
    help: String,
    literal_label: bool,
    selected: bool,
    disabled: bool,
    on_hover: impl Fn(&mut S, bool, &mut Tx) + 'static,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let label_style = TextStyle {
        weight: t.number("font-weight-medium").px(),
        ..t.text(TextRole::Label)
    };
    let mut name = text(label)
        .font(label_style)
        .color(t.color(if disabled {
            "text-muted"
        } else {
            "text-primary"
        }))
        .truncate()
        .a11y_hidden();
    if literal_label {
        name = name.literal_direction();
    }
    let mut details = col().grow(1.0).min_w(0.0).gap(2.0).child(name);
    if let Some(desc) = description.filter(|d| !d.is_empty()) {
        details = details.child(
            text(desc)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .wrap()
                .a11y_hidden(),
        );
    }
    let mut row_builder = ListRow::option(accessible_label, selected)
        .key(key)
        .help(help)
        .selection(RowSelection::Palette)
        .focus_ring(RowFocusRing::None)
        .activation(RowActivation::None)
        .focusable(false)
        .padding(t.space(Space::Md).px(), t.space(Space::Sm).px())
        .gap(t.space(Space::Sm).px())
        .disabled(disabled)
        .disabled_opacity(DISABLED_OPTION_OPACITY);
    if let Some(glyph) = leading_icon {
        let icon_size = t.length(Length::Icon).px();
        row_builder = row_builder.child(
            icon(glyph, icon_size)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        );
    }
    let row = row_builder
        .child(details)
        .on_hover_change(on_hover)
        .on_press_tx(on_press)
        .build_for(dark)
        .preserve_focus_on_press(true);
    if disabled {
        row.on_background_press(|_: &mut S, tx: &mut Tx| tx.live_only())
    } else {
        row
    }
}

#[cfg(test)]
#[path = "popup_list_tests.rs"]
mod tests;
