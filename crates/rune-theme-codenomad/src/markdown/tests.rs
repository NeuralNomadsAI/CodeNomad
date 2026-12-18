use super::*;
use rune_kit::markdown::{Block, parse};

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
    fn collect_checkboxes<'a>(
        v: &'a rune::rune_json::Value,
        out: &mut Vec<&'a rune::rune_json::Value>,
    ) {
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
    let is_checked = |node: &rune::rune_json::Value| {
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

#[test]
fn prose_exposes_h1_through_h6_a11y_levels() {
    let source = concat!(
        "# One\n\n",
        "## Two\n\n",
        "### Three\n\n",
        "#### Four\n\n",
        "##### Five\n\n",
        "###### Six\n\n",
        "> #### Nested Four\n",
        "> ##### Nested Five\n",
        "> ###### Nested Six\n",
    );
    let mut rt = rune::Runtime::new(
        source,
        |source, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                prose(
                    source,
                    false,
                    false,
                    false,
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

    fn collect_headings<'a>(node: &'a rune::rune_json::Value, out: &mut Vec<(&'a str, u64)>) {
        if node.get("role").and_then(|r| r.as_str()) == Some("heading")
            && let (Some(name), Some(level)) = (
                node.get("name").and_then(|n| n.as_str()),
                node.get("level").and_then(|l| l.as_u64()),
            )
        {
            out.push((name, level));
        }
        if let Some(children) = node.get("children").and_then(|c| c.as_array()) {
            for child in children {
                collect_headings(child, out);
            }
        }
    }

    let expected = [
        ("One", 1),
        ("Two", 2),
        ("Three", 3),
        ("Four", 4),
        ("Five", 5),
        ("Six", 6),
        ("Nested Four", 4),
        ("Nested Five", 5),
        ("Nested Six", 6),
    ];

    let tree = rt.accessibility_json();
    let mut ak_headings = Vec::new();
    collect_headings(&tree, &mut ak_headings);
    assert_eq!(
        ak_headings, expected,
        "AccessKit must preserve heading levels 1..=6 across split and nested headings"
    );

    let mirror: Vec<serde_json::Value> =
        serde_json::from_str(&rt.a11y_json()).expect("valid web a11y_json");
    let mirror_headings: Vec<(&str, u64)> = mirror
        .iter()
        .filter(|v| v["k"] == "heading")
        .map(|v| (v["t"].as_str().unwrap(), v["l"].as_u64().unwrap()))
        .collect();
    assert_eq!(
        mirror_headings, expected,
        "web a11y mirror must preserve heading levels 1..=6 across split and nested headings"
    );
}
