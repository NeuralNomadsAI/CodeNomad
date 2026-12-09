//! Shared overlay surfaces, scroll viewport, option row styling, and section headers for
//! CodeNomad selects, comboboxes, and pickers.

use crate::{Space, TextRole, kit, layout, tokens};
use rune::{Color, El, TextStyle, Transition, col, el, icon, row, text};
use rune_kit::{Kit, Placement, popover, scroll_bar};

pub(crate) const DISABLED_OPTION_OPACITY: f32 = 0.5;
pub(crate) const DISABLED_TRIGGER_OPACITY: f32 = 0.55;

/// CodeNomad Kit configuration for select/combobox overlays (`surface-control` trigger,
/// `surface-overlay` menu, 1px inset `border-base` ring, `menu-item-hover-bg` row hover).
pub(crate) fn select_kit(dark: bool) -> Kit {
    let t = tokens(dark);
    let mut k = kit(dark).clone();
    k.c.bg_base = t.color("surface-control");
    k.c.layer_01 = t.color("surface-overlay");
    k.c.text_base = t.color("text-primary");
    k.c.hover = t.color("menu-item-hover-bg");
    k.elevation = k.elevation.with_input(vec![rune::Shadow {
        inset: true,
        spread: 1.0,
        color: t.color("border-base"),
        ..Default::default()
    }]);
    k
}

/// Shared `surface-overlay` listbox container with 1px `border-base` border and square corners.
pub(crate) fn overlay_surface(key: impl Into<String>, label: &str) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    col()
        .key(key.into())
        .role("listbox")
        .label(label)
        .radius(k.radius.md)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
}

/// Shared scrollable viewport for listbox rows (`{key}-scroll-area` with scrollbar & edge fade).
pub(crate) fn scroll_viewport(key: &str, rows: El) -> El {
    let k = kit(layout::dark());
    scroll_bar(
        &k,
        &format!("{key}-scroll-area"),
        "scroll",
        popover::fit_scroll(rows),
    )
    .w_full()
    .shrink()
    .min_h(0.0)
}

/// Elevates and anchors an overlay surface to `anchor_key`, optionally constrained to `anchor_bounds`.
pub(crate) fn anchor_overlay(
    surface: El,
    anchor_key: &str,
    placement: Placement,
    gap: f32,
    anchor_bounds: Option<&str>,
    instant: bool,
) -> El {
    let k = kit(layout::dark());
    let elevated = k.elevate(surface, &k.elevation.floating);
    let mut anchored = popover::anchored(&k, elevated, anchor_key, placement, gap);
    if let Some(bounds) = anchor_bounds {
        anchored = anchored.anchored_in(bounds);
    }
    if instant {
        anchored = anchored.transition(Transition::none());
    }
    anchored
}

/// Shared rest fill and optional hover fill for picker/select option rows.
pub(crate) fn option_row_colors(
    dark: bool,
    selected: bool,
    highlighted: bool,
    disabled: bool,
) -> (Color, Option<Color>) {
    let t = tokens(dark);
    let bg = if selected {
        t.color("menu-item-selected-bg")
    } else if highlighted {
        t.color("menu-item-hover-bg")
    } else {
        Color::TRANSPARENT
    };
    let hover = (!disabled).then(|| {
        if selected {
            t.color("menu-item-selected-bg")
        } else {
            t.color("menu-item-hover-bg")
        }
    });
    (bg, hover)
}

/// Fixed 16x16 trailing checkmark slot for selectable option rows.
pub(crate) fn option_check_slot(dark: bool, selected: bool, accent: bool) -> El {
    let t = tokens(dark);
    let k = kit(dark);
    let glyph = if accent {
        k.glyph.check
    } else {
        k.glyph.check_small
    };
    let color = if accent {
        t.color("accent-primary")
    } else {
        t.color("text-primary")
    };
    el().size(16.0, 16.0).center().a11y_hidden().child(
        icon(glyph, 14.0)
            .color(color)
            .opacity(if selected { 1.0 } else { 0.0 }),
    )
}

/// Shared group/section heading inside grouped pickers (`surface-secondary`, bottom `border-base`).
pub(crate) fn section_heading(
    key: impl Into<String>,
    label: &str,
    top_border: bool,
    uppercase: bool,
) -> El {
    let t = tokens(layout::dark());
    let weight = if uppercase {
        t.number("font-weight-semibold").px()
    } else {
        t.number("font-weight-medium").px()
    };
    let style =
        TextStyle::new(t.number("font-size-xs").px(), weight)
            .lh((t.number("font-size-xs").px() * t.number("line-height-normal").px()).ceil());
    let heading_text = if uppercase {
        label.to_uppercase()
    } else {
        label.to_owned()
    };
    row()
        .key(key.into())
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-secondary"))
        .border_sides(
            [if top_border { 1.0 } else { 0.0 }, 0.0, 1.0, 0.0],
            t.color("border-base"),
        )
        .border_layout()
        .child(
            text(heading_text)
                .font(style)
                .color(t.color("text-muted"))
                .truncate(),
        )
}

/// Shared empty / no-results row inside pickers.
pub(crate) fn empty_row(key: &'static str, message: &str, centered: bool) -> El {
    let t = tokens(layout::dark());
    let mut r = row()
        .key(key)
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(if centered { Space::Md } else { Space::Sm }).px())
        .child(
            text(message)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted")),
        );
    if centered {
        r = r.justify_center();
    }
    r
}
