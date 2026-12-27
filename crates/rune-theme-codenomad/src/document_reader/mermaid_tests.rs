use super::source_code::{gutter_palette_key, layer_search_spans};
use super::*;

fn chain_flowchart(edges: usize) -> String {
    let mut source = String::from("flowchart LR\n");
    for i in 0..edges {
        source.push_str(&format!("  N{i} --> N{}\n", i + 1));
    }
    source
}

#[test]
fn mermaid_renders_500_edges_and_keeps_501_as_source() {
    assert!(mermaid(&chain_flowchart(500), "chart").is_ok());
    assert!(matches!(
        mermaid(&chain_flowchart(501), "chart"),
        Err(MermaidFallback::Failed)
    ));

    for (edges, preview) in [(500, true), (501, false)] {
        let md = format!("```mermaid\n{}```", chain_flowchart(edges));
        let mut rt = rune::Runtime::new(
            md,
            |md, cx| {
                crate::layout::render(cx, |_| {
                    markdown(
                        md,
                        None,
                        "Mermaid diagram",
                        "Details",
                        DetailsState::default(),
                        |_: &mut String, _, _| {},
                        |_, _, _, _| {},
                        |_, _| false,
                        |_, _| rune::el(),
                        |_| None,
                    )
                })
            },
            (880.0, 520.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.02);
        assert_eq!(
            rt.elements()
                .iter()
                .any(|el| el.label.as_deref() == Some("Mermaid diagram")),
            preview
        );
        if !preview {
            assert!(rt.accessibility_json().to_string().contains("flowchart LR"));
        }
    }
}

#[test]
fn gutter_memo_key_invalidates_when_palette_changes_at_same_luminance() {
    use crate::palettes::{
        ColorField, built_in, custom, increased_contrast, with_palette, with_resolved,
    };

    let first = built_in().iter().find(|p| p.dark).expect("dark palette");
    let second = built_in()
        .iter()
        .find(|p| p.dark && p.id != first.id)
        .expect("second dark palette");
    let contrast = increased_contrast(Some(first), true).expect("high-contrast variant");

    let key_first = with_palette(Some(first), || gutter_palette_key(true));
    let key_second = with_palette(Some(second), || gutter_palette_key(true));
    let key_contrast = with_palette(Some(contrast), || gutter_palette_key(true));
    assert_ne!(key_first, key_second);
    assert_ne!(key_first, key_contrast);

    let base_colors = first.colors();
    let muted_colors = base_colors
        .with(ColorField::TextMuted, "#C8A0FF")
        .expect("valid muted color");
    let custom_a = custom(Some("custom-gutter"), true, false, base_colors);
    let custom_b = custom(Some("custom-gutter"), true, false, muted_colors);
    let key_a = with_resolved(Some(custom_a), || gutter_palette_key(true));
    let key_b = with_resolved(Some(custom_b), || gutter_palette_key(true));
    assert_ne!(key_a, key_b);
}

#[test]
fn search_spans_split_at_syntax_boundaries_and_skip_unmatched_gaps() {
    let fg = tokens(true).color("accent-primary");
    let syntax = vec![(0..6, fg)];
    // Adjacent matches must retain the boundary of the active occurrence.
    let ranges = vec![3..9, 12..17, 17..22];
    let spans = layer_search_spans(
        true,
        22,
        &syntax,
        Some(SearchHighlights {
            ranges: &ranges,
            active: Some(1),
        }),
    );
    let ranges: Vec<_> = spans.iter().map(|span| span.start..span.end).collect();
    assert_eq!(ranges, [0..3, 3..6, 6..9, 12..17, 17..22]);
}

#[test]
fn readonly_source_uses_code_editor_gutter_and_preserves_text_key() {
    struct Scene {
        text: String,
        wrap: bool,
    }
    fn view(s: &Scene, cx: &mut rune::Cx<Scene>) -> El {
        crate::layout::render(cx, |_| {
            surface().child(source("main.rs", &s.text, s.wrap, Some(220.0)))
        })
    }
    let mut rt = rune::Runtime::new(
        Scene {
            text: "fn main() {}\n".into(),
            wrap: false,
        },
        view,
        (220.0, 200.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.02);
    let nodes = rt.elements();
    let numbers = nodes
        .iter()
        .find(|el| el.key.as_deref() == Some("gutter-numbers"))
        .expect("code_editor gutter numbers");
    let body = nodes
        .iter()
        .find(|el| el.key.as_deref() == Some("file-source-text"))
        .expect("selectable source text");
    assert_eq!(numbers.text.as_deref(), Some("1\n2"));
    assert_eq!(body.text.as_deref(), Some("fn main() {}\n"));
    assert!(
        !rt.accessibility_json()
            .to_string()
            .contains("gutter-numbers")
    );

    rt.update(|s, _| {
        s.text = format!("{}\ntail", "a".repeat(200));
        s.wrap = true;
    });
    rt.frame(0.02);
    let numbers = rt
        .elements()
        .into_iter()
        .find(|el| el.key.as_deref() == Some("gutter-numbers"))
        .expect("wrapped gutter numbers");
    let gutter_text = numbers.text.as_deref().expect("gutter text");
    assert!(
        gutter_text.starts_with("1\n\n") && gutter_text.ends_with("\n2"),
        "wrapped read-only gutter must leave continuation rows blank: {gutter_text:?}"
    );
}
