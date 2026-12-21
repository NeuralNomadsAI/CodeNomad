use super::compact_ghost_button;
use crate::{
    Length, Space, TextRole,
    chip::{Chip, ChipTone},
    disclosure::{DisclosureHeader, chevron_rtl},
    icons::REFRESH_CW,
    layout::{self, Layout},
    list_row::{RowFocusRing, apply_focus_ring},
    theme_context, tokens,
};
use rune::{Direction, El, GrowthSpec, ScrollSpec, Tx, col, text};
use std::rc::Rc;

const SAVED_RULES_MAX_HEIGHT: f32 = 240.0;
const MAX_A11Y_FIELD_CHARS: usize = 160;

/// Borrowed display fields for a single read-only saved Always Allow rule row.
#[derive(Clone, Copy, Debug)]
pub struct SavedRuleRow<'a> {
    pub action: &'a str,
    pub resource: &'a str,
}

/// Collapsible Always Allow rules sub-section inside **Status → Permissions**.
///
/// The reload button stays mounted outside the disclosure trigger so activating reload never
/// toggles collapse. Corners stay square; the optional count pill uses the shared chip radius.
#[allow(clippy::too_many_arguments)]
pub fn saved_permissions_disclosure<S: 'static>(
    title: &str,
    count: Option<usize>,
    open: bool,
    show_divider: bool,
    rtl: bool,
    reload: Option<(&str, bool, Box<dyn Fn(&mut S, &mut Tx)>)>,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
    content: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let dir = if rtl { Direction::Rtl } else { Direction::Ltr };
    let chev = chevron_rtl(open, 12.0).color(t.color("text-muted"));
    let toggle_min_h = if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        26.0
    };
    let a11y_label = match count {
        Some(n) => format!("{title} ({n})"),
        None => title.to_owned(),
    };
    let count_chip = count.map(|n| {
        Chip::new(n.to_string())
            .tone(ChipTone::Metadata)
            .padding(t.space(Space::Xs).px(), 1.0)
            .text_role(TextRole::Small)
            .build()
            .key("permission-saved-count")
    });
    let reload_btn = reload.map(|(reload_label, disabled, on_reload)| {
        let on_reload = Rc::new(on_reload);
        compact_ghost_button(&REFRESH_CW, reload_label, disabled, move |s, tx| {
            on_reload(s, tx);
        })
        .key("permission-saved-reload")
    });

    let header = DisclosureHeader::new(open)
        .key("permission-saved-toggle")
        .row_key("permission-saved-header")
        .label(a11y_label)
        .min_h(toggle_min_h)
        .py(t.space(Space::Xs).px())
        .row_gap(t.space(Space::Xs).px())
        .chevron(chev)
        .child(
            text(title)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .maybe_child(count_chip)
        .maybe_trailing(reload_btn)
        .on_toggle_tx(on_toggle)
        .build()
        .dir(dir);

    let mut block = col()
        .key("permission-saved-section")
        .full_width()
        .dir(dir)
        .separate(Space::Xs)
        .child(header);
    if show_divider {
        block = block
            .pt(t.space(Space::Xs).px())
            .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
            .border_layout();
    }
    if open && let Some(body) = content {
        block = block.child(body);
    }
    block
}

/// Bounded scrollable virtualized list of saved Always Allow rules (up to 2,000 items).
pub fn saved_permissions_list<S: 'static>(
    list_label: &str,
    count: usize,
    version: u64,
    rtl: bool,
    row_key: impl Fn(&S, usize, &mut String) + 'static,
    row_fields: impl for<'a> Fn(&'a S, usize) -> Option<SavedRuleRow<'a>> + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let dir = if rtl { Direction::Rtl } else { Direction::Ltr };
    let action_font = t.text(TextRole::Small);
    let resource_font = t.text(TextRole::Small).mono();
    let pad_xs = t.space(Space::Xs).px();
    let estimated_row_h = action_font.line_px() + resource_font.line_px() + pad_xs * 3.0 + 1.0;
    let overrides = theme_context::capture_overrides();

    let rows = col()
        .full_width()
        .role("list")
        .label(list_label)
        .growth(GrowthSpec::default())
        .no_scroll_anchor()
        .instant_changes()
        .virtual_rows_key_with(
            count,
            estimated_row_h,
            layout::formatted_row_key(row_key),
            move |state: &S, index| {
                theme_context::with_captured_overrides(overrides.as_ref(), || {
                    let Some(item) = row_fields(state, index) else {
                        return col().full_width();
                    };
                    saved_rule_row(item, index > 0, dir)
                })
            },
        )
        .virtual_rows_version((version, count));

    let viewport = col()
        .key("permission-saved-list")
        .role("region")
        .label(list_label)
        .dir(dir)
        .focusable(true)
        .full_width()
        .shrink()
        .min_h(0.0)
        .max_h(SAVED_RULES_MAX_HEIGHT)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(rows);

    let viewport = apply_focus_ring(viewport, dark, RowFocusRing::Default);
    layout::thin_scroll_bar(viewport)
}

fn saved_rule_row(item: SavedRuleRow<'_>, show_divider: bool, dir: Direction) -> El {
    let t = tokens(layout::dark());
    let pad_xs = t.space(Space::Xs).px();
    let pad_sm = t.space(Space::Sm).px();
    let action_font = t.text(TextRole::Small);
    let resource_font = t.text(TextRole::Small).mono();
    let a11y = format!(
        "{} · {}",
        bounded_a11y(item.action),
        bounded_a11y(item.resource)
    );
    let mut row_el = col()
        .full_width()
        .dir(dir)
        .role("listitem")
        .label(a11y)
        .px(pad_sm)
        .py(pad_xs)
        .gap(pad_xs)
        .child(
            text(item.action)
                .font(action_font)
                .color(t.color("text-primary"))
                .literal_direction()
                .wrap_anywhere()
                .selectable(true),
        )
        .child(
            text(item.resource)
                .font(resource_font)
                .color(t.color("text-secondary"))
                .literal_direction()
                .wrap_anywhere()
                .selectable(true),
        );
    if show_divider {
        row_el = row_el
            .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-divider"))
            .border_layout();
    }
    row_el
}

fn bounded_a11y(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = 0usize;
    let mut truncated = false;
    for ch in raw.chars() {
        if chars >= MAX_A11Y_FIELD_CHARS {
            truncated = true;
            break;
        }
        out.push(if ch.is_control() { ' ' } else { ch });
        chars += 1;
    }
    if truncated {
        out.push('…');
    }
    out
}
