//! Shared menu surface, item rows, and item icons for [`super`].
//!
//! Surface chrome, elevation, anchoring, and Escape dismissal reuse [`crate::shell::popover`] and
//! `rune_kit::headless` (`Listbox::as_menu`, `MenuItem`, `escape_dismiss_tx`), keeping container
//! `focusable(true).tab_index(-1)` for pointer-opened arrow admission, non-modal touch
//! anchor-click dismissal, and deferred post-focus-return callback delivery.
use super::Item;
use crate::layout::Layout;
use crate::shell::popover::{
    PopoverBorder, PopoverElevation, PopoverTransition, anchor_surface, overlay_chrome,
};
use crate::{Length, layout, tokens};
use rune::{El, Icon, Tx};
use rune_kit::{Placement, headless::escape_dismiss_tx, popover};
use std::rc::Rc;

/// Minimum width for wide single-line action menus (e.g. Home launcher recent projects).
pub const WIDE_MIN_WIDTH: f32 = 264.0;
/// Minimum width for the session header overflow menu.
pub const HEADER_MIN_WIDTH: f32 = 220.0;
/// Minimum width for compact toolbar overflow menus (e.g. Missions).
pub const COMPACT_OVERLAY_MIN_WIDTH: f32 = 200.0;
const MIN_ROW_TEXT_WIDTH: f32 = 140.0;

fn shortcut_width_budget(viewport_width: Option<f32>, dark: bool) -> f32 {
    let vw = viewport_width
        .filter(|w| w.is_finite() && *w > 0.0)
        .or_else(|| {
            let w = layout::viewport_size().0;
            (w.is_finite() && w > 0.0).then_some(w)
        });
    let Some(vw) = vw else {
        return f32::INFINITY;
    };
    let t = tokens(dark);
    let max_w = (vw - t.metric("actionMenu", "viewportInset").px()).max(0.0);
    let menu_chrome = 2.0
        * (t.metric("actionMenu", "paddingLeft").px()
            + t.metric("actionMenu", "borderTopWidth").px());
    let row_chrome = 2.0 * t.metric("actionMenuItem", "paddingLeft").px()
        + t.metric("actionMenuIcon", "width").px()
        + 3.0 * t.metric("actionMenuItem", "columnGap").px();
    (max_w - menu_chrome - row_chrome - MIN_ROW_TEXT_WIDTH).max(0.0)
}

/// Anchoring, sizing, and dismissal options for [`surface`].
#[derive(Clone, Copy, Debug)]
pub struct SurfaceOptions<'a> {
    pub placement: Placement,
    pub viewport_width: Option<f32>,
    pub bounds: Option<&'a str>,
    pub min_width: Option<f32>,
    pub touch: bool,
}

impl Default for SurfaceOptions<'_> {
    fn default() -> Self {
        Self {
            placement: Placement::BottomEnd,
            viewport_width: None,
            bounds: None,
            min_width: None,
            touch: false,
        }
    }
}

/// Shared menu item icon rendered in the standard `actionMenuIcon` slot with secondary ink.
pub fn item_icon(glyph: &'static Icon) -> El {
    item_icon_active(glyph, false)
}

/// Shared menu item icon using primary ink when active and secondary ink otherwise.
pub fn item_icon_active(glyph: &'static Icon, active: bool) -> El {
    let t = tokens(layout::dark());
    rune::icon(glyph, t.metric("actionMenuIcon", "width").px())
        .color(t.color(if active {
            "text-primary"
        } else {
            "text-secondary"
        }))
        .a11y_hidden()
}

pub fn item_row<S>(key: String, item: &Item<S>) -> El {
    item_row_with(key, item, false)
}

pub fn item_row_with<S>(key: String, item: &Item<S>, single_line: bool) -> El {
    item_row_in(key, item, single_line, None)
}

pub(super) fn item_row_in<S>(
    key: String,
    item: &Item<S>,
    single_line: bool,
    viewport_width: Option<f32>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let metric = |name| t.metric("actionMenuItem", name).px();
    let min_h = if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        metric("minHeight")
    };
    let shortcut = item
        .shortcut
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let description = item
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let combined_help = match (description, shortcut) {
        (Some(desc), Some(binding)) => Some(format!("{desc} ({binding})")),
        _ => None,
    };
    let help = combined_help.as_deref().or(description).or(shortcut);
    let inline_shortcut = shortcut.and_then(|binding| {
        crate::primitives::keybind_hint_within(binding, shortcut_width_budget(viewport_width, dark))
    });
    let mut slot = rune::row()
        .size(
            t.metric("actionMenuIcon", "width").px(),
            t.metric("actionMenuIcon", "height").px(),
        )
        .center()
        .a11y_hidden();
    if let Some(icon) = &item.icon {
        slot = slot.child(icon());
    }
    let label = rune::text(&item.label)
        .font(
            rune::TextStyle::new(metric("fontSize"), metric("fontWeight")).lh(metric("lineHeight")),
        )
        .color(t.color(if item.muted_label {
            "text-muted"
        } else {
            "text-primary"
        }))
        .shrink()
        .min_w(0.0);
    let label = if single_line {
        label.truncate()
    } else {
        label.wrap_anywhere()
    };
    let mut visual = rune::row()
        .w_full()
        .min_h(min_h)
        .px(metric("paddingLeft"))
        .py(metric("paddingTop"))
        .gap(metric("columnGap"))
        .items_center()
        .radius(metric("borderRadius"))
        .no_focus_ring()
        .focus_highlight(t.color("menu-item-hover-bg"))
        .child(slot)
        .child(label);
    if let Some(hint) = inline_shortcut {
        visual = visual
            .child(rune::spacer().a11y_hidden())
            .child(hint.key("shortcut").a11y_hidden());
    }
    if !item.disabled {
        visual = visual.cursor(rune::Cursor::Pointer);
    }
    // Explanations must stay reachable by keyboard, even on inert commands.
    let mut entry = rune_kit::headless::MenuItem::new(&key, &item.label).visual(visual);
    if let Some(checked) = item.checked {
        entry = if item.radio {
            entry.radio(checked)
        } else {
            entry.checked(checked)
        };
    }
    if let Some(binding) = shortcut {
        entry = entry.shortcut(crate::primitives::shortcut_keys(binding));
    }
    if let Some(help) = help {
        // An empty description keeps Rune from announcing the tooltip as a second shortcut.
        entry = entry
            .description(description.unwrap_or_default())
            .help(help);
    }
    let mut row = entry
        .build_menu_item(key, false)
        .aria_disabled(item.disabled);
    if item.selected {
        row = row.fill(t.color("menu-item-selected-bg"));
    }
    if item.disabled {
        row = row.opacity(t.metric("actionMenuDisabled", "opacity").px());
    }
    row
}

/// Maps controlled menu items into shared rows, keeping disabled items keyboard-reachable and inert.
pub fn controlled_rows<S: 'static>(
    items: impl IntoIterator<Item = Item<S>>,
    single_line: bool,
) -> impl Iterator<Item = El> {
    controlled_rows_in(items, single_line, None)
}

/// Maps controlled menu items into shared rows constrained to `viewport_width`, keeping disabled
/// items keyboard-reachable and inert.
pub fn controlled_rows_in<S: 'static>(
    items: impl IntoIterator<Item = Item<S>>,
    single_line: bool,
    viewport_width: Option<f32>,
) -> impl Iterator<Item = El> {
    items.into_iter().map(move |item| {
        let row = item_row_in(item.key.clone(), &item, single_line, viewport_width);
        if item.disabled {
            row
        } else {
            let select = item.on_select;
            row.on_press(move |s: &mut S, tx: &mut rune::Tx| select(s, tx))
        }
    })
}

pub fn surface<S: 'static>(
    key: String,
    label: &str,
    trigger_key: &str,
    options: SurfaceOptions<'_>,
    rows: impl IntoIterator<Item = El>,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let default_min = t.metric("actionMenu", "minWidth").px();
    let max_w = options
        .viewport_width
        .map(|width| (width - t.metric("actionMenu", "viewportInset").px()).max(0.0));
    let min_w = options.min_width.unwrap_or(default_min);
    let min_w = max_w.map_or(min_w, |max_w| min_w.min(max_w));
    let pad_x = t.metric("actionMenu", "paddingLeft").px();
    let pad_y = t.metric("actionMenu", "paddingTop").px().max(5.0);
    let mut content = overlay_chrome(
        rune::col()
            .focusable(true)
            .tab_index(-1)
            .focus_return(trigger_key)
            .min_w(min_w)
            .min_h(0.0)
            .px(pad_x)
            .py(pad_y)
            .child(popover::fit_scroll(rune::col().children(rows)).hover_scrollbar()),
        dark,
        PopoverBorder::Base,
        true,
    );
    if let Some(max_w) = max_w {
        content = content.max_w(max_w);
    }
    let content = rune_kit::headless::Listbox::new(key)
        .as_menu()
        .label(label)
        .container(content)
        .build();
    let content = if options.touch {
        // The list must remain a touch target even before the outside press is dispatched.
        let dismiss = Rc::new(dismiss);
        let outside = dismiss.clone();
        let anchor = trigger_key.to_owned();
        escape_dismiss_tx(
            content
                .autofocus()
                .on_any_press(move |_: &mut S, _, point, tx| {
                    if !(0.0..point.w).contains(&point.x) || !(0.0..point.h).contains(&point.y) {
                        let outside = outside.clone();
                        tx.element_at_in(
                            &anchor,
                            point.window_x,
                            point.window_y,
                            move |s: &mut S, hit, tx| {
                                if hit.is_none() {
                                    outside(s, tx);
                                }
                            },
                        );
                    }
                }),
            move |s, tx| dismiss(s, tx),
        )
    } else {
        content
            .modal_tx(true, dismiss)
            .modal_wheel_outside(options.viewport_width.is_none())
    };
    anchor_surface(
        content,
        trigger_key,
        options.placement,
        t.popover_gap(),
        options.bounds,
        PopoverElevation::Floating,
        PopoverTransition::Identity,
    )
}
