use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, TextStyle, col, el, row, text};

pub fn card(contents: impl IntoIterator<Item = El>) -> El {
    col()
        .full_width()
        .inset_surface()
        .pad(Space::Sm)
        .separate(Space::Sm)
        .children(contents)
}

pub fn external_link(label: &str, url: &'static str) -> El {
    let t = tokens(layout::dark());
    let ink = t.color("accent-primary");
    rune::rich(label, vec![rune::Span::new(0, label.len()).underline(ink)])
        .color(ink)
        .text_role(TextRole::Small)
        .wrap()
        .href(url)
        .focusable(true)
}

/// ST16: Provider footer (`Claude`, etc.) aligned to the trailing (right) edge below the usage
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
    let mut block = col().full_width().separate(Space::Xs).child(
        layout::action_row()
            .justify_between()
            .child(text(label).wrap().text_role(TextRole::Small))
            .child(
                row()
                    .flex_wrap()
                    .separate(Space::Xs)
                    .child(text(value).wrap_anywhere().text_role(TextRole::Small))
                    .children(reset.map(|value| {
                        text(value)
                            .wrap()
                            .text_role(TextRole::Small)
                            .color(t.color("text-tertiary"))
                    })),
            ),
    );
    if let Some((name, percent)) = meter {
        // ST16: Thin 8px square progress bar (`h-2 border border-base` in Solid provider-usage-panel.tsx).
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
            .border(1.0, t.color("border-base"))
            .border_layout()
            .role("progressbar")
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
