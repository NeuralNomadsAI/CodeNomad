use crate::{
    Space, TextRole,
    git_panel::{REFRESH_CW, icon_button},
    layout::{self, Layout},
    tokens,
};
use rune::{El, ScrollSpec, col, el, row, text};

const BAR_HEIGHT_PX: f32 = 12.0;
const ACTIVITY_MAX_H_PX: f32 = 256.0;
const DATE_COL_W_PX: f32 = 84.0;
const COUNT_COL_MIN_W_PX: f32 = 44.0;
const MODEL_BAR_LABEL_MAX_W_PX: f32 = 220.0;

pub fn caption(value: impl Into<String>) -> El {
    text(value.into()).wrap().text_role(TextRole::Small)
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
    icon_button(&REFRESH_CW, label, disabled, None, press).key("stats-refresh")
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

pub fn model_row(cells: [String; 5], header: bool) -> El {
    let t = tokens(layout::dark());
    row()
        .role("row")
        .full_width()
        .separate(Space::Xs)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .children(cells.into_iter().enumerate().map(|(i, value)| {
            let role = if header {
                "columnheader"
            } else if i == 0 {
                "rowheader"
            } else {
                "cell"
            };
            col()
                .role(role)
                .label(value.clone())
                .grow(if i == 0 { 2.0 } else { 1.0 })
                .min_w(0.0)
                .py(t.space(Space::Sm).px())
                .child(caption(value).a11y_hidden())
        }))
}

fn bar_track(fraction: f32, fill_token: &str) -> El {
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
        track = track.child(el().grow(clamped).full_height().fill(t.color(fill_token)));
    }
    if clamped < 1.0 {
        track = track.child(el().grow(1.0 - clamped).full_height());
    }
    track
}

pub fn model_bars(items: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    col()
        .key("stats-model-bars")
        .full_width()
        .min_w(0.0)
        .pad(Space::Sm)
        .separate(Space::Xs)
        .border(1.0, t.color("border-base"))
        .children(items)
        .hover_scrollbar()
}

pub fn model_bar(model: &str, steps: String, fraction: f32, name: String) -> El {
    row()
        .role("group")
        .label(name)
        .full_width()
        .min_w(0.0)
        .center_y()
        .separate(Space::Sm)
        .child(
            el().grow(1.0)
                .min_w(0.0)
                .max_w(MODEL_BAR_LABEL_MAX_W_PX)
                .child(
                    text(model)
                        .truncate()
                        .text_role(TextRole::Small)
                        .a11y_hidden(),
                ),
        )
        .child(bar_track(fraction, "accent-primary"))
        .child(
            row()
                .min_w(COUNT_COL_MIN_W_PX)
                .justify_end()
                .child(caption(steps).a11y_hidden()),
        )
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
        .child(bar_track(fraction, "accent-primary"))
        .child(
            row()
                .min_w(COUNT_COL_MIN_W_PX)
                .justify_end()
                .child(caption(steps).a11y_hidden()),
        )
}

#[cfg(test)]
#[test]
fn metrics_share_tracks_and_reflow_when_the_panel_resizes() {
    fn view(_: &(), cx: &mut rune::Cx<()>) -> El {
        let columns = cx
            .window_layout_with("stats-metrics", |rect| metric_columns(rect[2]))
            .unwrap_or(2);
        metrics(
            columns,
            (0..12).map(|i| {
                metric(
                    if i == 0 {
                        "A much longer metric label"
                    } else {
                        "Metric"
                    },
                    i.to_string(),
                    None,
                    None,
                )
                .key(format!("metric-{i}"))
            }),
        )
    }
    let mut rt = rune::Runtime::new((), view, (1100.0, 900.0), rune::Env::new(false, 1.0));
    for (width, columns) in [(1100.0, 4), (390.0, 2), (1100.0, 4)] {
        rt.set_viewport((width, 900.0), 1.0);
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let elements = rt.elements();
        let card = |i| {
            elements
                .iter()
                .find(|node| node.key.as_deref() == Some(&format!("metric-{i}")))
                .unwrap()
                .rect
        };
        let gap = tokens(false).space(Space::Sm).px();
        let expected = (width - (columns - 1) as f32 * gap) / columns as f32;
        for i in 0..12 {
            let [x, y, w, h] = card(i);
            let first = card(i / columns * columns);
            assert!(
                (w - expected).abs() <= 1.0,
                "{width}: card {i} is {w}, expected {expected}"
            );
            assert!((x - (i % columns) as f32 * (expected + gap)).abs() <= 1.0);
            assert_eq!([y, h], [first[1], first[3]]);
        }
        assert!(card(columns)[1] > card(0)[1]);
    }
}

#[cfg(test)]
#[test]
fn bar_charts_fit_desktop_and_mobile_widths_without_overflow() {
    fn view(dark: &bool, cx: &mut rune::Cx<bool>) -> El {
        crate::settings::render(cx, *dark, None, |_| {
            col()
                .full_width()
                .separate(Space::Sm)
                .child(model_bars([
                    model_bar("anthropic/claude-opus-4-1", "120".into(), 1.0, "m1".into())
                        .key("model-bar-0"),
                    model_bar("openai/gpt-5.4 · high", "60".into(), 0.5, "m2".into())
                        .key("model-bar-1"),
                    model_bar("google/gemini-4-neon", "0".into(), 0.0, "m3".into())
                        .key("model-bar-2"),
                ]))
                .child(activity_chart([
                    activity("2026-11-28", "42".into(), 1.0, "a1".into()).key("act-bar-0"),
                    activity("2026-11-29", "21".into(), 0.5, "a2".into()).key("act-bar-1"),
                ]))
        })
    }
    for dark in [false, true] {
        for width in [1100.0, 360.0] {
            let mut rt = rune::Runtime::new(dark, view, (width, 700.0), rune::Env::new(dark, 1.0));
            rt.frame(1.0 / 60.0);
            for key in [
                "stats-model-bars",
                "stats-activity-chart",
                "model-bar-0",
                "model-bar-1",
                "model-bar-2",
                "act-bar-0",
                "act-bar-1",
            ] {
                let node = rt
                    .elements()
                    .into_iter()
                    .find(|n| n.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key}"));
                assert!(
                    node.rect[0] + node.rect[2] <= width + 1.0,
                    "overflow on {key} at {width}: {:?}",
                    node.rect
                );
                assert!(
                    node.rect[3] >= BAR_HEIGHT_PX,
                    "{key} too short: {:?}",
                    node.rect
                );
            }
        }
    }
}
