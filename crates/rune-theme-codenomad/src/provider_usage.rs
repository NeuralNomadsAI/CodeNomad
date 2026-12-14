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
        let clamped = percent.clamp(0.0, 100.0);
        let ratio = (clamped / 100.0) as f32;
        let bar_color = t.color(if percent >= 80.0 {
            "status-error"
        } else if percent >= 50.0 {
            "status-warning"
        } else {
            "status-success"
        });
        let mut track = row()
            .full_width()
            .h(8.0)
            .fill(t.color("surface-inset"))
            .border(1.0, t.color("border-base").alpha(0.5))
            .border_layout()
            .role("progressbar")
            .range_value(clamped, 0.0, 100.0)
            .label(name);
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
        block = block.child(track);
    }
    block
}

/// Compact quota bar rendered inside the collapsed Usage section header.
pub fn compact_quota_bar(label: &str, percent: f64, value_text: &str) -> El {
    let t = tokens(layout::dark());
    let clamped = percent.clamp(0.0, 100.0);
    let ratio = (clamped / 100.0) as f32;
    let bar_color = t.color(if percent >= 80.0 {
        "status-error"
    } else if percent >= 50.0 {
        "status-warning"
    } else {
        "status-success"
    });
    let mut track = row()
        .key("status-usage-header-quota-bar")
        .grow(1.0)
        .shrink()
        .min_w(48.0)
        .max_w(112.0)
        .h(6.0)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base").alpha(0.5))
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

    fn meters<'a>(tree: &'a Value, found: &mut Vec<&'a Value>) {
        if tree["role"] == "progress-indicator" {
            found.push(&tree["range"]);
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
                    .child(compact_quota_bar("Compact", 64.25, "64%"))
            })
        },
        (320.0, 160.0),
        rune::Env::new(false, 1.0),
    );
    rt.frame(0.0);
    let tree = rt.accessibility_json();
    let mut bars = Vec::new();
    meters(&tree, &mut bars);
    let expected = json!([64.25, 0.0, 100.0, null]);
    assert_eq!(bars, [&expected; 2]);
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

#[cfg(test)]
#[test]
fn usage_card_uses_secondary_surface_and_middle_dot_before_reset() {
    fn view(_: &(), _: &mut rune::Cx<()>) -> El {
        layout::with_appearance(true, || {
            card([reading(
                "Weekly",
                "0% used".into(),
                Some("Resets Fri".into()),
                Some(("Weekly".into(), 0.0)),
            )])
            .key("usage-card")
        })
    }
    let mut runtime = rune::Runtime::new((), view, (320.0, 150.0), rune::Env::new(true, 1.0));
    runtime.frame(0.0);
    let elements = runtime.elements();
    let card_el = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("usage-card"))
        .expect("usage card");
    let t = tokens(true);
    assert_eq!(
        card_el.fill,
        t.color("surface-secondary"),
        "usage card must use --surface-secondary, not --surface-inset"
    );
    assert!(
        elements.iter().any(|el| el.text.as_deref() == Some("·")),
        "usage reading with reset must render a middle dot separator"
    );
    let label = elements
        .iter()
        .find(|el| el.text.as_deref() == Some("Weekly"))
        .expect("window label");
    assert_eq!(
        label.text_style.as_ref().map(|f| f.weight),
        Some(600.0),
        "usage window label must be semibold (600), got {:?}",
        label.text_style
    );
}
