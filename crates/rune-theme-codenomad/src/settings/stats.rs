#[cfg(test)]
mod tests;

use crate::{
    Space, TextRole,
    button::{Button, ControlSize},
    feedback,
    icon_button::{IconButton, IconButtonProfile},
    icons::{ARROW_LEFT, REFRESH_CW},
    launcher::ARROW_RIGHT,
    layout::{self, Layout},
    segmented::{self, SegmentedActivation},
    tokens,
};
use rune::{El, ScrollSpec, col, el, row, text};
use rune_kit::headless::table::{
    TableRole, aria_cell, aria_column_header, aria_row, aria_row_header, aria_table,
};

const BAR_HEIGHT_PX: f32 = 12.0;
const ACTIVITY_MAX_H_PX: f32 = 256.0;
const DATE_COL_W_PX: f32 = 84.0;
const COUNT_COL_MIN_W_PX: f32 = 44.0;
const MODEL_TABLE_MIN_W_PX: f32 = 460.0;
const TOOL_TABLE_MIN_W_PX: f32 = 540.0;

pub fn caption(value: impl Into<String>) -> El {
    crate::primitives::caption(value)
}

pub fn heading(value: &str) -> El {
    text(value)
        .wrap()
        .text_role(TextRole::Heading)
        .role("heading")
}

pub fn status_note(key: &'static str, message: &str) -> El {
    caption(message).key(key).role("status").label(message)
}

pub fn error_message(key: &'static str, message: &str) -> El {
    feedback::inline_error(message).label(message).key(key)
}

pub fn filter_bar(groups: impl IntoIterator<Item = El>) -> El {
    if super::stacked_controls() {
        col().full_width().separate(Space::Sm).children(groups)
    } else {
        row()
            .full_width()
            .flex_wrap()
            .items_end()
            .separate(Space::Md)
            .children(groups)
    }
}

pub fn filter_field(label: &str, control: El) -> El {
    col()
        .shrink()
        .min_w(0.0)
        .separate(Space::Xs)
        .child(caption(label))
        .child(control)
}

pub fn filter_segments<S: 'static>(
    key: &'static str,
    label: &str,
    options: &[&str],
    selected: Option<usize>,
    disabled: bool,
    locale: &str,
    choose: impl Fn(&mut S, usize) + 'static,
) -> El {
    segmented::kit_fit(
        Some(key),
        label,
        options,
        selected,
        disabled,
        SegmentedActivation::ExplicitCommit,
        Some(locale),
        move |s, index, _| choose(s, index),
    )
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

pub fn previous_period<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    IconButton::action(&ARROW_LEFT, label)
        .profile(IconButtonProfile::Toolbar)
        .mirror_in_rtl(true)
        .disabled(disabled)
        .on_press_tx(press)
        .key("stats-period-prev")
        .build()
}

pub fn next_period<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    IconButton::action(&ARROW_RIGHT, label)
        .profile(IconButtonProfile::Toolbar)
        .mirror_in_rtl(true)
        .disabled(disabled)
        .on_press_tx(press)
        .key("stats-period-next")
        .build()
}

pub fn latest_period<S: 'static>(
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    Button::secondary(label)
        .control_size(compact_button_size())
        .disabled(disabled)
        .key("stats-period-latest")
        .on_press_tx(press)
        .build()
}

pub fn period_controls(label: &str, picker: El, actions: impl IntoIterator<Item = El>) -> El {
    let mut field = filter_field(label, picker);
    if super::stacked_controls() {
        field = field.grow(1.0);
    }
    row()
        .full_width()
        .flex_wrap()
        .items_end()
        .separate(Space::Md)
        .child(field)
        .child(
            row()
                .center_y()
                .flex_wrap()
                .separate(Space::Xs)
                .children(actions),
        )
}

pub fn period(label: &str, picker: El, refresh: El) -> El {
    period_controls(label, picker, [refresh])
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

pub fn tool_metrics(columns: usize, items: impl IntoIterator<Item = El>) -> El {
    col()
        .key("stats-tool-metrics")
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
                .separate(Space::Xs)
                .child(caption(label).shrink().min_w(0.0))
                .children(info),
        )
        .child(text(value).wrap().text_role(TextRole::Title))
        .children(detail)
}

pub fn model_table(label: &str, header: [String; 5], rows: impl IntoIterator<Item = El>) -> El {
    let table = aria_table(col(), TableRole::Table, Some(label), None, None)
        .full_width()
        .child(model_row(header, true))
        .children(rows);
    table_container("stats-models-scroll", MODEL_TABLE_MIN_W_PX, table)
}

pub fn model_row(cells: [String; 5], header: bool) -> El {
    table_row(cells, None, header)
}

pub fn tool_table(label: &str, header: [String; 6], rows: impl IntoIterator<Item = El>) -> El {
    let table = aria_table(col(), TableRole::Table, Some(label), None, None)
        .full_width()
        .child(tool_row(header, None, true))
        .children(rows);
    table_container("stats-tools-scroll", TOOL_TABLE_MIN_W_PX, table)
}

pub fn tool_row(cells: [String; 6], duration_label: Option<String>, header: bool) -> El {
    table_row(cells, duration_label, header)
}

pub fn list_footer(
    key: &'static str,
    label: &str,
    summary: String,
    actions: impl IntoIterator<Item = El>,
) -> El {
    row()
        .key(key)
        .role("group")
        .label(label)
        .full_width()
        .flex_wrap()
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .child(caption(summary))
        .child(
            row()
                .center_y()
                .flex_wrap()
                .separate(Space::Xs)
                .children(actions),
        )
}

pub fn list_action<S: 'static>(
    key: &'static str,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    Button::secondary(label)
        .control_size(compact_button_size())
        .disabled(disabled)
        .key(key)
        .on_press_tx(press)
        .build()
}

fn compact_button_size() -> ControlSize {
    if layout::touch_controls() {
        ControlSize::Large
    } else {
        ControlSize::Small
    }
}

fn table_container(key: &'static str, min_w: f32, table: El) -> El {
    if super::stacked_controls() {
        let scroller = col()
            .key(key)
            .full_width()
            .min_w(0.0)
            .scroll_x()
            .child(table.min_w(min_w));
        rune_kit::ScrollBar::scroll_bar_styled(scroller, layout::scroll_bar_style().horizontal())
    } else {
        table
    }
}

fn table_row<const N: usize>(cells: [String; N], last_label: Option<String>, header: bool) -> El {
    let t = tokens(layout::dark());
    aria_row(row(), None, None, None)
        .full_width()
        .separate(Space::Xs)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .children(cells.into_iter().enumerate().map(|(i, value)| {
            let accessible = if !header && i + 1 == N {
                last_label.clone().unwrap_or_else(|| value.clone())
            } else {
                value.clone()
            };
            let cell = if header {
                aria_column_header(col(), accessible, None, None)
            } else if i == 0 {
                // The left-to-right name hugs its text, so it starts at the column edge in RTL.
                aria_row_header(col().items_start(), accessible, None)
            } else {
                aria_cell(col(), false, None, None).label(accessible)
            };
            let mut label = caption(value).a11y_hidden();
            if !header && i == 0 {
                label = label.literal_direction();
            }
            cell.grow(if i == 0 { 2.0 } else { 1.0 })
                .min_w(0.0)
                .py(t.space(Space::Sm).px())
                .child(label)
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
        .hover_scrollbar()
}

pub fn activity(date: &str, steps: String, fraction: f32, name: String) -> El {
    row()
        .role("group")
        .label(name)
        .full_width()
        .min_w(0.0)
        .center_y()
        .separate(Space::Sm)
        .child(
            el().w(DATE_COL_W_PX)
                .child(caption(date).literal_direction().a11y_hidden()),
        )
        .child(bar_track(fraction))
        .child(
            row()
                .min_w(COUNT_COL_MIN_W_PX)
                .justify_end()
                .child(caption(steps).a11y_hidden()),
        )
}
