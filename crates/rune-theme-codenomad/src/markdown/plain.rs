use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// The words `source` draws, without its Markdown signs, a line per block. A tight list item
/// does not end before a block inside it: `split_nested` breaks the line there too.
pub fn plain_text(source: &str, split_nested: bool) -> String {
    let mut plain = String::new();
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    for event in Parser::new_ext(source, options) {
        match event {
            Event::Text(text) | Event::Code(text) => plain.push_str(&text),
            Event::Start(Tag::List(_) | Tag::CodeBlock(_) | Tag::BlockQuote(_)) if split_nested => {
                plain.push('\n')
            }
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
fn words_lose_their_signs_and_nested_items_stay_apart() {
    let plain = plain_text("**a** `b`\n\n- [c](https://example.org)\n  - d", true);
    let words: Vec<_> = plain.split_whitespace().collect();
    assert_eq!(words, ["a", "b", "c", "d"]);
}
