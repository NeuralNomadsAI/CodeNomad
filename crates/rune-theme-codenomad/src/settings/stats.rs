use crate::{
    Space, TextRole,
    icon_button::{IconButton, IconButtonProfile},
    icons::REFRESH_CW,
    layout::{self, Layout},
    tokens,
};
use rune::{El, ScrollSpec, col, el, row, text};
use rune_kit::headless::table::{TableRole, aria_cell, aria_column_header, aria_row, aria_table};

const BAR_HEIGHT_PX: f32 = 12.0;
const ACTIVITY_MAX_H_PX: f32 = 256.0;
const DATE_COL_W_PX: f32 = 84.0;
const COUNT_COL_MIN_W_PX: f32 = 44.0;

pub fn caption(value: impl Into<String>) -> El {
    crate::primitives::caption(value)
}

pub fn heading(value: &str) -> El {
    text(value)
        .wrap()
        .text_role(TextRole::Heading)
        .role("heading")
}

pub fn refresh<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    IconButton::action(&REFRESH_CW, label)
        .profile(IconButtonProfile::Toolbar)
        .disabled(disabled)
        .on_press_tx(press)
        .key("stats-refresh")
        .build()
}

pub fn period(label: &str, picker: El, refresh: El) -> El {
    let mut field = col()
        .shrink()
        .min_w(0.0)
        .separate(Space::Xs)
        .child(caption(label))
        .child(picker);
    if super::stacked_controls() {
        field = field.grow(1.0);
    }
    row()
        .full_width()
        .flex_wrap()
        .items_end()
        .separate(Space::Md)
        .child(field)
        .child(refresh)
}

pub fn metric_columns(width: f32) -> usize {
    let t = tokens(layout::dark());
    let wide = 4.0 * 140.0 + 3.0 * t.space(Space::Sm).px();
    if width >= wide { 4 } else { 2 }
}

pub fn metrics(columns: usize, items: impl IntoIterator<Item = El>) -> El {
    col()
        .key("stats-metrics")
        .full_width()
        .equal_columns(columns)
        .separate(Space::Sm)
        .children(items)
}

pub fn metric(label: &str, value: String, info: Option<El>, detail: Option<El>) -> El {
    let t = tokens(layout::dark());
    col()
        .min_w(0.0)
        .pad(Space::Md)
        .separate(Space::Xs)
        .border(1.0, t.color("border-base"))
        .fill(t.color("surface-inset"))
        .child(
            row()
                .center_y()
                .flex_wrap()
                .separate(Space::Xs)
                .child(caption(label))
                .children(info),
        )
        .child(text(value).wrap().text_role(TextRole::Title))
        .children(detail)
}

pub fn model_table(label: &str, header: [String; 5], rows: impl IntoIterator<Item = El>) -> El {
    aria_table(col(), TableRole::Table, Some(label), None, None)
        .full_width()
        .child(model_row(header, true))
        .children(rows)
}

pub fn model_row(cells: [String; 5], header: bool) -> El {
    let t = tokens(layout::dark());
    aria_row(row(), None, None, None)
        .full_width()
        .separate(Space::Xs)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .children(cells.into_iter().enumerate().map(|(i, value)| {
            let cell = if header {
                aria_column_header(col(), value.clone(), None, None)
            } else if i == 0 {
                // `rune_kit::headless::table` (pin 51bc5b5) has no `aria_row_header` helper.
                col().role("rowheader").label(value.clone())
            } else {
                aria_cell(col(), false, None, None).label(value.clone())
            };
            cell.grow(if i == 0 { 2.0 } else { 1.0 })
                .min_w(0.0)
                .py(t.space(Space::Sm).px())
                .child(caption(value).a11y_hidden())
        }))
}

fn bar_track(fraction: f32) -> El {
    let t = tokens(layout::dark());
    let clamped = if fraction.is_finite() {
        fraction.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut track = row()
        .remaining()
        .min_w(16.0)
        .h(BAR_HEIGHT_PX)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .a11y_hidden();
    if clamped > 0.0 {
        track = track.child(
            el().grow(clamped)
                .full_height()
                .fill(t.color("accent-primary")),
        );
    }
    if clamped < 1.0 {
        track = track.child(el().grow(1.0 - clamped).full_height());
    }
    track
}

pub fn activity_chart(items: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    col()
        .key("stats-activity-chart")
        .full_width()
        .min_w(0.0)
        .max_h(ACTIVITY_MAX_H_PX)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .pad(Space::Sm)
        .separate(Space::Xs)
        .border(1.0, t.color("border-base"))
        .children(items)
}

pub fn activity(date: &str, steps: String, fraction: f32, name: String) -> El {
    row()
        .role("group")
        .label(name)
        .full_width()
        .min_w(0.0)
        .center_y()
        .separate(Space::Sm)
        .child(el().w(DATE_COL_W_PX).child(caption(date).a11y_hidden()))
        .child(bar_track(fraction))
        .child(
            row()
                .min_w(COUNT_COL_MIN_W_PX)
                .justify_end()
                .child(caption(steps).a11y_hidden()),
        )
}
