use pulldown_cmark::{Event, Options, Parser, TagEnd};

/// The words `source` draws, without its Markdown signs, a line per block.
pub fn plain_text(source: &str) -> String {
    let mut plain = String::new();
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    for event in Parser::new_ext(source, options) {
        match event {
            Event::Text(text) | Event::Code(text) => plain.push_str(&text),
            Event::SoftBreak
            | Event::HardBreak
            | Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::CodeBlock
                | TagEnd::TableCell
                | TagEnd::TableHead
                | TagEnd::TableRow,
            ) => plain.push('\n'),
            _ => {}
        }
    }
    plain
}

#[test]
fn signs_and_link_targets_are_not_part_of_the_words() {
    let words = plain_text("**a** `b`\n\n- [c](https://example.org)");
    assert_eq!(words, "a b\nc\n");
}
