use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, TextStyle, col, el, row, text};

pub fn card(contents: impl IntoIterator<Item = El>) -> El {
    crate::card::Card::secondary()
        .frame_border(crate::card::CardBorder::Subtle)
        .pad_style(crate::card::CardPadding::Panel)
        .separate(Space::Sm)
        .children(contents)
        .build()
}

pub fn external_link(label: &str, url: &'static str) -> El {
    let caption = label.to_owned();
    crate::button::Button::<()>::link(label)
        .control_size(crate::button::ControlSize::Small)
        .navigation_link(true)
        .label_with(move |style, ink| {
            rune::rich(
                &caption,
                vec![rune::Span::new(0, caption.len()).underline(ink)],
            )
            .font(style)
            .color(ink)
            .wrap()
            .shrink()
            .min_w(0.0)
        })
        .build()
        .href(url)
}

/// Provider footer (`Claude`, etc.) aligned to the trailing (right) edge below the usage
/// bars in normal weight, matching Solid `ProviderUsagePanel`.
pub fn provider_footer(name: &str) -> El {
    let t = tokens(layout::dark());
    let footer_font = TextStyle::new(
        t.text(TextRole::Small).size,
        t.number("font-weight-regular").px(),
    );
    row().full_width().justify_end().pt(2.0).child(
        text(name)
            .font(footer_font)
            .color(t.color("text-secondary"))
            .truncate()
            .shrink()
            .min_w(0.0)
            .help(name)
            .key("status-usage-provider"),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuotaLevel {
    Normal,
    Warning,
    Critical,
}

fn clamp_percent(percent: f64) -> f64 {
    if percent.is_nan() {
        0.0
    } else {
        percent.clamp(0.0, 100.0)
    }
}

fn quota_level(percent: f64) -> QuotaLevel {
    let clamped = clamp_percent(percent);
    if clamped >= 80.0 {
        QuotaLevel::Critical
    } else if clamped >= 50.0 {
        QuotaLevel::Warning
    } else {
        QuotaLevel::Normal
    }
}

fn quota_level_token(level: QuotaLevel) -> &'static str {
    match level {
        QuotaLevel::Critical => "status-error",
        QuotaLevel::Warning => "status-warning",
        QuotaLevel::Normal => "status-success",
    }
}

// Deliberately bypasses `rune_kit::Progress` (pin `51bc5b5` lacks a11y-only labels,
// threshold fill color, and custom track height); migrate once upstream `Progress`
// exposes those knobs.
fn quota_bar_track(label: impl Into<String>, percent: f64, height: f32) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let clamped = clamp_percent(percent);
    let ratio = (clamped / 100.0) as f32;
    let bar_color = t.color(quota_level_token(quota_level(clamped)));
    let mut track = row()
        .h(height)
        .fill(t.color("surface-inset"))
        .border(1.0, crate::card::subtle_border_color(dark))
        .border_layout()
        .role("progressbar")
        .range_value(clamped, 0.0, 100.0)
        .label(label);
    if ratio > 0.0 {
        track = track.child(
            el().h_full()
                .grow(ratio)
                .min_w(0.0)
                .fill(bar_color)
                .a11y_hidden(),
        );
    }
    if ratio < 1.0 {
        track = track.child(el().h_full().grow(1.0 - ratio).min_w(0.0).a11y_hidden());
    }
    track
}

pub fn reading(
    label: &str,
    value: String,
    reset: Option<String>,
    meter: Option<(String, f64)>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let small = t.text(TextRole::Small);
    let label_font =
        rune::TextStyle::new(small.size, t.number("font-weight-semibold").px()).lh(small.line_px());
    let value_font =
        rune::TextStyle::new(small.size, t.number("font-weight-medium").px()).lh(small.line_px());
    let mut trailing = row()
        .flex_wrap()
        .center_y()
        .separate(Space::Xs)
        .child(text(value).wrap_anywhere().font(value_font));
    if let Some(reset_text) = reset {
        trailing = trailing
            .child(
                text("·")
                    .text_role(TextRole::Small)
                    .color(t.color("text-tertiary"))
                    .a11y_hidden(),
            )
            .child(
                text(reset_text)
                    .wrap()
                    .text_role(TextRole::Small)
                    .color(t.color("text-tertiary")),
            );
    }
    let mut block = col().full_width().separate(Space::Xs).child(
        layout::action_row()
            .justify_between()
            .child(text(label).wrap().font(label_font))
            .child(trailing),
    );
    if let Some((name, percent)) = meter {
        // Thin 8px square progress bar (`h-2 border border-base bg-surface-inset` in Solid).
        block = block.child(quota_bar_track(name, percent, 8.0).full_width());
    }
    block
}

/// Compact quota bar rendered inside the collapsed Usage section header.
pub fn compact_quota_bar(label: &str, percent: f64, value_text: &str) -> El {
    let t = tokens(layout::dark());
    let track = quota_bar_track(label, percent, 6.0)
        .key("status-usage-header-quota-bar")
        .grow(1.0)
        .shrink()
        .min_w(48.0)
        .max_w(112.0);
    row()
        .key("status-usage-header-quota")
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .max_w(160.0)
        .items_center()
        .justify_end()
        .gap(t.space(Space::Xs).px())
        .child(track)
        .child(
            text(value_text)
                .key("status-usage-header-quota-value")
                .text_role(TextRole::Small)
                .color(t.color("text-muted")),
        )
}

#[cfg(test)]
#[test]
fn quota_bars_announce_percentage() {
    use serde_json::{Value, json};

    fn meters<'a>(tree: &'a Value, found: &mut Vec<(&'a str, &'a Value)>) {
        if tree["role"] == "progress-indicator" {
            found.push((tree["name"].as_str().unwrap_or_default(), &tree["range"]));
        }
        for child in tree["children"].as_array().into_iter().flatten() {
            meters(child, found);
        }
    }
    let mut rt = rune::Runtime::new(
        (),
        |_, cx| {
            layout::render(cx, |_| {
                col()
                    .child(reading(
                        "Plan",
                        "$35.75 / $100".into(),
                        None,
                        Some(("Usage".into(), 64.25)),
                    ))
                    .child(
                        col()
                            .key("bar-compact")
                            .child(compact_quota_bar("Compact", 64.25, "64%")),
                    )
                    .child(
                        col()
                            .key("bar-overflow")
                            .child(compact_quota_bar("Overflow", 140.0, "100%")),
                    )
                    .child(
                        col()
                            .key("bar-nan")
                            .child(compact_quota_bar("NaN", f64::NAN, "0%")),
                    )
            })
        },
        (320.0, 200.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let mut bars = Vec::new();
    meters(&tree, &mut bars);
    assert_eq!(
        bars,
        [
            ("Usage", &json!([64.25, 0.0, 100.0, null])),
            ("Compact", &json!([64.25, 0.0, 100.0, null])),
            ("Overflow", &json!([100.0, 0.0, 100.0, null])),
            ("NaN", &json!([0.0, 0.0, 100.0, null])),
        ]
    );
}

#[cfg(test)]
#[test]
fn quota_level_preserves_exact_thresholds_and_clamps_bounds() {
    assert_eq!(quota_level(f64::NAN), QuotaLevel::Normal);
    assert_eq!(quota_level(-10.0), QuotaLevel::Normal);
    assert_eq!(quota_level(0.0), QuotaLevel::Normal);
    assert_eq!(quota_level(49.99), QuotaLevel::Normal);
    assert_eq!(quota_level(50.0), QuotaLevel::Warning);
    assert_eq!(quota_level(79.99), QuotaLevel::Warning);
    assert_eq!(quota_level(80.0), QuotaLevel::Critical);
    assert_eq!(quota_level(100.0), QuotaLevel::Critical);
    assert_eq!(quota_level(150.0), QuotaLevel::Critical);
}

#[cfg(test)]
#[test]
fn quota_help_uses_an_actual_web_link() {
    fn view(_: &(), _: &mut rune::Cx<()>) -> El {
        card([external_link("Usage", "https://chatgpt.com/settings/usage")])
    }
    let mut runtime = rune::Runtime::new((), view, (320.0, 150.0), rune::Env::new(false, 1.0));
    runtime.frame(0.0);
    let items: Vec<serde_json::Value> = serde_json::from_str(&runtime.a11y_json()).unwrap();
    assert!(
        items
            .iter()
            .any(|item| item["k"] == "link" && item["h"] == "https://chatgpt.com/settings/usage")
    );
}
