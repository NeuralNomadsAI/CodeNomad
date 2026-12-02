use super::style::PROSE_ACCENT;
use super::*;
use rune_kit::markdown::{Block, parse};
use rune_kit::syntax;

#[test]
fn prose_accent_scopes_markdown_style_colors_without_synthetic_highlights() {
    let source = "Plain **Lead** and [**Linked**](https://example.test) and `**code**`.\n\n```\n**fence**\n```";
    for dark in [false, true] {
        let k = kit(dark);
        let t = tokens(dark);
        let assistant_style = format!("{:?}", prose_style(&k, dark, true));
        assert!(
            assistant_style.contains("strong_weight: 400.0"),
            "assistant strong_weight must match Solid font-weight-regular: {assistant_style}"
        );
        assert!(
            assistant_style.contains(&format!(
                "strong_color: Some({:?})",
                t.color("message-assistant-border")
            )),
            "assistant strong_color must match message-assistant-border: {assistant_style}"
        );
        assert!(
            assistant_style.contains(&format!(
                "heading_color: Some({:?})",
                t.color("text-primary")
            )),
            "assistant heading_color must match text-primary: {assistant_style}"
        );

        let user_style = with_prose_accent(ProseAccent::User, || {
            format!("{:?}", prose_style(&k, dark, true))
        });
        assert!(
            user_style.contains("strong_weight: 400.0"),
            "user strong_weight must match Solid font-weight-regular: {user_style}"
        );
        assert!(
            user_style.contains(&format!(
                "strong_color: Some({:?})",
                t.color("message-user-border")
            )),
            "user strong_color must match message-user-border: {user_style}"
        );
        assert!(
            user_style.contains(&format!(
                "heading_color: Some({:?})",
                t.color("message-user-border")
            )),
            "user heading_color must match message-user-border: {user_style}"
        );

        assert_eq!(
            PROSE_ACCENT.with(std::cell::Cell::get),
            ProseAccent::Assistant
        );
        let (highlights, active_image) =
            prose_highlights(source, dark, None, &|_| ImageSearch::Inline);
        assert!(highlights.is_empty());
        assert_eq!(active_image, None);
    }
}

#[test]
fn prose_renders_task_checkboxes_aligned_tables_and_currency_safe_math() {
    let source = concat!(
        "- [x] Done task\n",
        "- [ ] Open task\n\n",
        "| Left | Center | Right |\n",
        "|:-----|:------:|------:|\n",
        "| L | C | R |\n\n",
        "Formula $x^2 + \\alpha = \\beta$ costs $10.00 (range $0.60 to $12.50, 0,04 $US).\n\n",
        "$$\\sum_{i=1}^n i = \\frac{n(n+1)}{2}$$"
    );
    let mut rt = rune::Runtime::new(
        source,
        |source, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                prose(
                    source,
                    false,
                    false,
                    true,
                    None,
                    |_: &mut &str, _, _| {},
                    |_: &mut &str, _, _, _| {},
                    |_| None,
                    |_, _| true,
                    |card, _| card,
                    |card, _| card,
                )
            })
        },
        (720.0, 500.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.02);

    let checkboxes: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| el.role == "checkbox")
        .collect();
    assert_eq!(checkboxes.len(), 2, "must render both GFM task checkboxes");

    let a11y_json = rt.accessibility_json();
    let a11y = a11y_json.to_string();
    fn collect_checkboxes<'a>(v: &'a serde_json::Value, out: &mut Vec<&'a serde_json::Value>) {
        if v.get("role").and_then(|r| r.as_str()) == Some("check-box") {
            out.push(v);
        }
        if let Some(children) = v.get("children").and_then(|c| c.as_array()) {
            for child in children {
                collect_checkboxes(child, out);
            }
        }
    }
    let mut cb_nodes = Vec::new();
    collect_checkboxes(&a11y_json, &mut cb_nodes);
    assert_eq!(
        cb_nodes.len(),
        2,
        "must expose two checkbox a11y nodes: {a11y}"
    );
    let is_checked = |node: &serde_json::Value| {
        node.get("toggled")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("true"))
            || node
                .get("states")
                .and_then(|s| s.as_array())
                .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("checked")))
    };
    assert!(
        is_checked(cb_nodes[0]) && !is_checked(cb_nodes[1]),
        "first task must be checked and second unchecked: {cb_nodes:?}"
    );
    let plain_a11y = a11y.replace(['\u{2066}', '\u{2069}'], "");
    assert!(
        plain_a11y.contains("x² + α = β"),
        "inline math must render Unicode math"
    );
    assert!(
        plain_a11y.contains("$10.00")
            && plain_a11y.contains("$0.60 to $12.50")
            && plain_a11y.contains("0,04 $US"),
        "monetary dollar amounts must remain untouched: {plain_a11y}"
    );
    assert!(
        plain_a11y.contains("∑ᵢ₌₁ⁿ i = n(n+1)/2"),
        "display math block must render cleanly"
    );
    let parsed = parse(&literal_breaks(source));
    let table = parsed.iter().find_map(|b| match b {
        Block::Table(t) => Some(t),
        _ => None,
    });
    assert_eq!(
        table.map(|t| t.align.as_slice()),
        Some([rune::Align::Start, rune::Align::Center, rune::Align::End].as_slice()),
        "table column alignments must preserve Left/Center/Right"
    );
}

#[cfg(test)]
#[test]
fn markdown_ba56_ba62_ba59_ba42_ba61_parity() {
    let source = concat!(
        "1. First item with `inline_code` inside\n",
        "   - Nested bullet item\n",
        "2. Second plain item\n\n",
        "| Col | Val |\n",
        "| --- | --- |\n",
        "| A | 1 |\n",
        "| B | 2 |\n\n",
        "```rust\n",
        "let greeting = \"hello\";\n",
        "```\n"
    );
    let dark = true;
    let k = kit(dark);
    let t = tokens(dark);
    let style = prose_style(&k, dark, true);
    let dbg = format!("{style:?}");

    // Body font scaled slightly (~13.35px) to match Solid Chromium 13px advance.
    assert!(
        dbg.contains("size: 13.35"),
        "markdown body size should be ~13.35px: {dbg}"
    );
    for dark in [false, true] {
        let t = tokens(dark);
        let style = prose_style(&kit(dark), dark, true);
        let dbg = format!("{style:?}");
        assert!(dbg.contains(&format!("code_bg: {:?}", t.color("surface-muted"))));
        assert!(dbg.contains(&format!(
            "inline_code_text: Some({:?})",
            t.color("text-primary")
        )));
        assert!(dbg.contains("inline_code_weight: 400.0"));
    }
    // Code block line-height 19px and off-white strings (not green).
    assert!(
        dbg.contains("line_height: 19.0"),
        "code block line-height must be 19px: {dbg}"
    );
    let stheme = codenomad_syntax_theme(&k, dark);
    let str_col = stheme.color(syntax::Syntax::String);
    assert!(
        str_col.r > 0.55
            && str_col.g > 0.55
            && str_col.b > 0.55
            && (str_col.g - str_col.r).abs() < 0.1,
        "dark code block string color must be off-white (not green): {str_col:?}"
    );

    // Layout checks in a 720px viewport for lists and content-fitted grid tables.
    let mut rt = rune::Runtime::new(
        source,
        |source, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                prose(
                    source,
                    false,
                    false,
                    true,
                    None,
                    |_: &mut &str, _, _| {},
                    |_: &mut &str, _, _, _| {},
                    |_| None,
                    |_, _| true,
                    |card, _| card,
                    |card, _| card,
                )
            })
        },
        (720.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.02);
    let elements = rt.elements();

    // Ordered list markers are white body font and baseline-aligned even with inline code.
    let marker1 = elements
        .iter()
        .find(|el| el.role == "list-marker" && el.text.as_deref() == Some("1."))
        .expect("ordered marker 1.");
    assert_eq!(
        marker1.text_color,
        Some(t.color("text-primary")),
        "ordered list marker must be white (text-primary)"
    );
    assert!(
        (marker1.rect[2] - 24.0).abs() <= 0.5,
        "ordered list marker column width should be 24px (1.5rem), got {:?}",
        marker1.rect
    );
    let item1_text = elements
        .iter()
        .find(|el| el.text.as_deref().is_some_and(|s| s.contains("First item")))
        .expect("first list item text");
    assert!(
        (marker1.rect[1] - item1_text.rect[1]).abs() <= 1.0,
        "ordered marker 1. must align vertically with item text containing inline code: marker={:?} text={:?}",
        marker1.rect,
        item1_text.rect
    );
    // Nested unordered bullet renders as a solid round disc in primary ink.
    let disc = elements
        .iter()
        .find(|el| el.radius >= 900.0 && el.fill == t.color("text-primary"))
        .expect("nested unordered bullet must render as a solid white round disc");
    assert!(
        disc.rect[2] >= 4.0 && disc.rect[2] <= 8.0,
        "bullet disc diameter should be ~5-6px, got {:?}",
        disc.rect
    );

    // Short 2-column table sizes to content (< 360px in a 720px viewport) with
    // square corners (radius 0.0) and horizontal + vertical grid rules.
    let table_el = elements
        .iter()
        .find(|el| el.role == "table")
        .expect("rendered markdown table");
    assert!(
        table_el.rect[2] < 360.0,
        "short 2-column table must size to content instead of stretching to 720px, got {:?}",
        table_el.rect
    );
    assert_eq!(
        table_el.radius, 0.0,
        "markdown table must keep square corners (0.0), got {}",
        table_el.radius
    );
    let table_prefix = format!("{}/", table_el.path);
    let header_row = elements
        .iter()
        .find(|el| el.path.starts_with(&table_prefix) && el.key.as_deref() == Some("th"))
        .expect("markdown table header row");
    assert_eq!(
        header_row.fill,
        t.color("surface-secondary"),
        "markdown table header row must keep surface-secondary fill"
    );
    assert_eq!(
        header_row.radius, 0.0,
        "markdown table header row must keep square corners (0.0)"
    );
    let body_row = elements
        .iter()
        .find(|el| el.path.starts_with(&table_prefix) && el.key.as_deref() == Some("r0"))
        .expect("markdown table body row");
    for row in [header_row, body_row] {
        assert!((35.0..=37.0).contains(&row.rect[3]), "{:?}", row.rect);
    }
    let has_col_rule = elements.iter().any(|el| {
        el.path.starts_with(&table_prefix)
            && el.key.as_deref() == Some("rule")
            && el.fill == t.color("border-divider")
    });
    let has_row_rule = elements
        .iter()
        .any(|el| el.path.starts_with(&table_prefix) && el.key.as_deref() == Some("s0"));
    let has_end_rule = elements
        .iter()
        .any(|el| el.path.starts_with(&table_prefix) && el.key.as_deref() == Some("s-end"));
    assert!(
        has_col_rule && has_row_rule && has_end_rule,
        "markdown table must draw horizontal row rules, bottom rule, and vertical column rules"
    );
}
