use super::*;
use crate::markdown::{file_markdown, literal_breaks};
use rune_kit::markdown::{Block, parse};

fn events(source: &str) -> Vec<Event<'_>> {
    Parser::new_ext(
        source,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH,
    )
    .collect()
}

fn plain(events: &[Event<'_>]) -> String {
    events
        .iter()
        .filter_map(|event| match event {
            Event::Text(text) | Event::Code(text) => Some(text.as_ref()),
            _ => None,
        })
        .collect()
}

#[test]
fn presentation_tags_keep_text_and_render_without_attributes() {
    let value = literal_breaks(
        r#"H<sub>2</sub>O x<SUP>2</SUP> <kbd onclick="do('>')">Ctrl+K</kbd><br>next<br/>again <b>bold</b> <em>italics</em> <del>old</del>"#,
    );
    let parsed = events(&value);
    assert_eq!(
        plain(&parsed),
        "H₂O x² Ctrl+K\u{2028}next\u{2028}again bold italics old"
    );
    assert!(
        parsed
            .iter()
            .any(|e| matches!(e, Event::Code(code) if code.as_ref() == "Ctrl+K"))
    );
    assert!(parsed.contains(&Event::Start(Tag::Strong)));
    assert!(parsed.contains(&Event::Start(Tag::Emphasis)));
    assert!(parsed.contains(&Event::Start(Tag::Strikethrough)));
    assert!(!value.contains("onclick"));
}

#[test]
fn simple_html_tables_become_native_markdown_tables() {
    let source = "<table class='x'>\n<thead><tr><th>One</th><th>Two</th></tr></thead>\n\
        <tbody><tr><td>A|B</td><td>H<sub>2</sub>O</td></tr></tbody>\n</table>\n\nNext.";
    for value in [literal_breaks(source), file_markdown(source)] {
        let parsed = events(&value);
        assert!(parsed.contains(&Event::Start(Tag::TableHead)));
        assert_eq!(
            parsed
                .iter()
                .filter(|e| matches!(e, Event::Start(Tag::TableCell)))
                .count(),
            4
        );
        assert_eq!(plain(&parsed), "OneTwoA|BH₂ONext.");
    }
    let no_head = file_markdown("<table><tr><td>body</td></tr></table>");
    assert!(events(&no_head).contains(&Event::Start(Tag::TableHead)));
    assert_eq!(plain(&events(&no_head)), "body");
}

#[test]
fn unsafe_and_invalid_html_remain_literal_without_consuming_neighbors() {
    let deep = format!(
        "{}deep{}",
        "<b>".repeat(MAX_DEPTH + 1),
        "</b>".repeat(MAX_DEPTH + 1)
    );
    for source in [
        "seen <b><i>x</b></i> after",
        "<script>call('<b>x</b>');</script>",
        "<style>body{}</style>",
        "seen <object><kbd>inside</kbd>[link](https://example.test) https://example.test</object> after",
        "<table><tr><th>missing close</tr></table>",
        &deep,
    ] {
        let value = literal_breaks(source);
        let parsed = events(&value);
        assert_eq!(plain(&parsed).trim(), source);
        assert!(
            parsed
                .iter()
                .all(|e| !matches!(e, Event::Html(_) | Event::InlineHtml(_)))
        );
        assert!(
            parse(&value)
                .iter()
                .all(|block| matches!(block, Block::Para(text) if text.links.is_empty()))
        );
    }
}

#[test]
fn rejected_fragments_keep_late_nested_tags_and_excess_table_columns() {
    let too_deep = format!(
        "prefix {}{}<kbd>late</kbd>{} end <b>safe</b>",
        "<b>".repeat(MAX_DEPTH + 1),
        "x".repeat(MAX_FRAGMENT_BYTES),
        "</b>".repeat(MAX_DEPTH + 1),
    );
    let value = literal_breaks(&too_deep);
    assert_eq!(
        plain(&events(&value)),
        too_deep.replace("<b>safe</b>", "safe")
    );
    let table = format!(
        "<table><tr>{}<th>last</th></tr></table>",
        "<th>x</th>".repeat(KIT_TABLE_COLUMNS)
    );
    let value = file_markdown(&table);
    assert_eq!(plain(&events(&value)), table);
}

#[test]
fn html_code_keeps_literal_math() {
    for source in [
        "`$x^2$`",
        "<code>$x^2$</code>",
        "<KBD class='key'>$x^2$</KBD>",
    ] {
        let input = format!("{source} and $y^2$");
        let value = literal_breaks(&input);
        let parsed = events(&value);
        assert_eq!(plain(&parsed), "$x^2$ and y²");
        assert!(
            parsed
                .iter()
                .any(|e| matches!(e, Event::Code(code) if code.as_ref() == "$x^2$")),
            "{source} => {parsed:?}"
        );
    }
    let value = literal_breaks("<code>\n$$\nx^2\n$$\n</code>");
    assert_eq!(plain(&events(&value)).trim(), "$$ x^2 $$");
}

#[test]
fn nested_keyboard_tags_keep_math_literal_until_the_outer_close() {
    let value = literal_breaks("<kbd><kbd>Ctrl</kbd> $x^2$</kbd> and $y^2$");
    assert_eq!(plain(&events(&value)), "Ctrl $x^2$ and y²");
}

#[test]
fn display_math_delimiters_preserve_html_code() {
    let value = literal_breaks("$$\n<code>x^2</code>\n$$");
    let parsed = events(&value);
    assert_eq!(plain(&parsed), "$$x^2$$");
    assert!(
        parsed
            .iter()
            .any(|e| matches!(e, Event::Code(code) if code.as_ref() == "x^2"))
    );
}

#[test]
fn html_code_preserves_prose_and_next_display_math() {
    use pulldown_cmark::CodeBlockKind::Fenced;

    for source in [
        "Texte\n$$\ny^2\n$$",
        "$$\n<code>x^2</code>\n$$\nTexte\n$$\ny^2\n$$",
    ] {
        let value = literal_breaks(source);
        assert!(
            parse(&value)
                .iter()
                .any(|block| matches!(block, Block::Para(p) if p.text.contains("Texte"))),
            "{value}"
        );
        assert!(
            events(&value).windows(2).any(|pair| matches!(
                pair,
                [Event::Start(Tag::CodeBlock(Fenced(info))), Event::Text(body)]
                    if info.as_ref() == "math" && body.trim() == "y²"
            )),
            "{value}"
        );
    }
}

#[test]
fn paragraph_display_delimiters_are_consumed_once() {
    use crate::markdown::normalize::literal_breaks_with_images_uncached;

    let source = "$$\n<code>x^2</code>\n\n$$\nTexte\n$$\n\ny^2\n$$";
    let value = literal_breaks_with_images_uncached(source, false, &|_, _| None);
    assert!(
        parse(&value)
            .iter()
            .any(|block| matches!(block, Block::Para(p) if p.text.contains("Texte")))
    );
    assert_eq!(plain(&events(&value)).trim(), "$$x^2$$Textey²");
}

#[test]
fn decoded_code_entities_cannot_break_out_into_markdown() {
    let code = literal_breaks("`<kbd>Ctrl</kbd>`");
    assert_eq!(plain(&events(&code)), "<kbd>Ctrl</kbd>");
    let code = literal_breaks("<code>&lt;x&gt;</code>");
    assert!(
        events(&code)
            .iter()
            .any(|e| matches!(e, Event::Code(code) if code.as_ref() == "<x>"))
    );
    let code =
        literal_breaks("before <code>&#10;&#10;[link](https://example.org)&#10;&#10;</code>");
    let parsed = parse(&code);
    assert!(
        matches!(parsed.as_slice(), [Block::Para(text)] if text.links.is_empty()
        && text.text.contains("[link](https://example.org)"))
    );
}

#[test]
fn file_previews_suppress_active_html_without_removing_neighboring_text() {
    let source =
        "before\n\n<script>\nconst s = '<script>';\n</script>\nafter <iframe>frame</iframe> end";
    let value = file_markdown(source);
    assert_eq!(plain(&events(&value)), "beforeafter  end");
    let broken = file_markdown("<script>unclosed");
    assert_eq!(plain(&events(&broken)), "<script>unclosed");
}
