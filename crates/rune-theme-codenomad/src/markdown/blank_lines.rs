use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// Rune drops trailing whitespace from a paragraph, so a kept blank line holds this character.
const BLANK: char = '\u{200b}';

/// Draws every blank line typed after a paragraph as one line, which Markdown would collapse.
/// Blank lines after other blocks keep the block's own margin.
pub(super) fn keep(source: &str) -> String {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut result = String::with_capacity(source.len());
    let mut last = 0;
    let mut image = false;
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Paragraph) => image = false,
            // Rune gives an image its own block: a line added after it would become a paragraph.
            Event::Start(Tag::Image { .. }) => image = true,
            Event::End(TagEnd::Paragraph) if !image => {
                let end = range.start + source[range].trim_end().len();
                let after = &source[end..];
                let next = after.trim_start();
                if next.is_empty() {
                    continue;
                }
                let gap = &after[..after.len() - next.len()];
                result.push_str(&source[last..end]);
                // A lazy continuation line, so it also stays inside a list item or a quote.
                for _ in 1..gap.matches('\n').count() {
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

    fn height(source: &'static str, accent: ProseAccent) -> f32 {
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
                            |_: &mut (&str, ProseAccent), _, _| {},
                            |_: &mut (&str, ProseAccent), _, _, _| {},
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
        rt.elements()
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
        assert_eq!(copied("1\n\u{200b}\n\n2").as_deref(), Some("1\n\n2"));
        assert_eq!(
            copied("1\n\u{200b}\n\u{200b}\n\n2").as_deref(),
            Some("1\n\n\n2")
        );
        assert_eq!(copied("1\n\n2"), None);
    }
}
