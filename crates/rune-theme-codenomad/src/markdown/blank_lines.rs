use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// Rune drops trailing whitespace from a paragraph, so a kept blank line holds this character.
const BLANK: char = '\u{200b}';

/// Draws every blank line typed after a paragraph as one line, which Markdown would collapse.
/// Blank lines after other blocks keep the block's own margin.
pub(super) fn keep(source: &str) -> String {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let is_gap = |c: char| c.is_whitespace() || c == '>';
    let mut result = String::with_capacity(source.len());
    let mut last = 0;
    let mut other_block = false;
    let mut quotes = 0usize;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::BlockQuote(_)) => quotes += 1,
            Event::End(TagEnd::BlockQuote(_)) => quotes -= 1,
            // Rune reads a table right under a line of text, where this parser sees a paragraph,
            // and gives an image its own block: neither can take a line after it.
            Event::Start(Tag::Paragraph) => other_block = source[range].lines().any(table_rule),
            Event::Start(Tag::Image { .. }) => other_block = true,
            Event::End(TagEnd::Paragraph) if !other_block => {
                let end = range.start + source[range].trim_end().len();
                if source[end..].trim_start_matches(is_gap).is_empty() {
                    continue;
                }
                // A line with fewer `>` ends a quote, whose own margin then separates it.
                let blank_lines = source[end..]
                    .split('\n')
                    .skip(1)
                    .take_while(|line| {
                        line.trim_start_matches(is_gap).is_empty()
                            && line.matches('>').count() == quotes
                    })
                    .count();
                result.push_str(&source[last..end]);
                // A lazy continuation line, so it also stays inside a list item or a quote.
                for _ in 0..blank_lines {
                    result.push_str("  \n");
                    result.push(BLANK);
                }
                last = end;
            }
            _ => {}
        }
    }
    result.push_str(&source[last..]);
    result
}

fn table_rule(line: &str) -> bool {
    line.contains('|')
        && line.contains('-')
        && line
            .chars()
            .all(|c| matches!(c, '|' | '-' | ':' | '>') || c.is_whitespace())
}

/// The copied text without [`BLANK`]. Rune already puts one blank line between paragraphs, so
/// the last kept line of each gap goes away. A selection across messages does not pass here.
pub(super) fn copied(text: &str) -> Option<String> {
    text.contains(BLANK)
        .then(|| text.replace("\n\u{200b}\n\n", "\n\n").replace(BLANK, ""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{ProseAccent, prose, with_prose_accent};

    type Message = (&'static str, ProseAccent);

    fn drawn(source: &'static str, accent: ProseAccent) -> rune::Runtime<Message> {
        let mut rt = rune::Runtime::new(
            (source, accent),
            |&(source, accent), cx| {
                crate::layout::render_with_dark(cx, true, |_| {
                    let body = with_prose_accent(accent, || {
                        prose(
                            source,
                            false,
                            false,
                            false,
                            None,
                            |_: &mut Message, _, _| {},
                            |_: &mut Message, _, _, _| {},
                            |_| None,
                            |_, _| true,
                            |card, _| card,
                            |card, _| card,
                        )
                    });
                    rune::col().child(rune::col().key("message").w_full().child(body))
                })
            },
            (720.0, 500.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.02);
        rt
    }

    fn height(source: &'static str, accent: ProseAccent) -> f32 {
        drawn(source, accent)
            .elements()
            .into_iter()
            .find(|el| el.path.ends_with("message"))
            .expect("message")
            .rect[3]
    }

    #[test]
    fn a_sent_message_keeps_each_blank_line() {
        let user = |source| height(source, ProseAccent::User);
        assert_eq!(user("1\n\n2"), user("1\nx\n2"));
        assert_eq!(user("1\n\n\n\n2"), user("1\nx\nx\nx\n2"));
        assert_eq!(keep("1\n\n"), "1\n\n");
        assert_eq!(user("> 1\n>\n>\n> 2"), user("> 1\n> x\n> x\n> 2"));
        assert_eq!(keep("> 1\n\n> 2"), "> 1\n\n> 2");
        assert_eq!(keep("> > 1\n>\n> 2"), "> > 1\n>\n> 2");
        let table = "1\n| a | b |\n|---|---|\n| c | d |\n\n2";
        assert_eq!(keep(table), table);
        let code = "```\n1\n\n\n2\n```";
        assert_eq!(keep(code), code);
    }

    #[test]
    fn a_reply_separates_paragraphs_by_half_a_line() {
        let reply = |source| height(source, ProseAccent::Assistant);
        assert_eq!(reply("1\n\n2"), reply("1\n2") + 10.0);
    }

    #[test]
    fn copying_leaves_no_invisible_character() {
        for source in ["1\n\n2", "1\n\n\n\n2"] {
            let mut rt = drawn(source, ProseAccent::User);
            let clipboard = rune::clipboard::memory();
            rt.use_clipboard(&clipboard);
            rt.update(|_, tx| tx.select_all_text("message"));
            rt.frame(0.02);
            rt.key(rune::KeyEvent {
                key: rune::Key::Command('c'),
                mods: rune::Mods {
                    cmd: true,
                    ..Default::default()
                },
            });
            rt.frame(0.02);
            let content = clipboard.content().expect("copied");
            assert_eq!(content.text(), source);
            assert!(content.html().is_none_or(|html| !html.contains(BLANK)));
        }
    }
}
