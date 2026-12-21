use codenomad_client::prompt::Mention;
use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Query {
    Command(Range<usize>),
    Mention(Range<usize>),
}

// JS \s includes BOM and excludes NEXT LINE.
pub fn whitespace(c: char) -> bool {
    c == '\u{feff}' || (c != '\u{85}' && c.is_whitespace())
}

pub fn mention_start(text: &str, offset: usize) -> bool {
    !offset.checked_sub(1).is_some_and(|i| {
        let lead = text.as_bytes()[i];
        lead.is_ascii_alphanumeric() || b"_./\\:+~-".contains(&lead)
    })
}

pub fn query(text: &str, caret: usize) -> Option<Query> {
    let before = text.get(..caret)?;
    if let Some(command) = text.strip_prefix('/') {
        let end = command
            .find(whitespace)
            .map_or(text.len(), |first| first + 1);
        if (1..=end).contains(&caret) {
            return Some(Query::Command(0..caret));
        }
    }
    for (at, ch) in before.char_indices().rev() {
        if whitespace(ch) {
            break;
        }
        if ch == '@' && mention_start(before, at) {
            return Some(Query::Mention(at..caret));
        }
    }
    None
}

pub fn token_matches<'a>(text: &'a str, token: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
    let bracketed = token.starts_with('[') && token.ends_with(']');
    (!token.is_empty())
        .then(move || text.match_indices(token))
        .into_iter()
        .flatten()
        .filter_map(move |(start, found)| {
            let end = start + found.len();
            let boundary = bracketed
                || mention_start(text, start) && text[end..].chars().next().is_none_or(whitespace);
            boundary.then_some(start..end)
        })
}

pub fn mention_span(
    text: &str,
    token: &str,
    excluded: &[Range<usize>],
) -> Option<(Range<usize>, Mention)> {
    let range = token_matches(text, token).find(|range| {
        excluded
            .iter()
            .all(|span| range.end <= span.start || range.start >= span.end)
    })?;
    let start = text[..range.start].encode_utf16().count();
    let mention = Mention {
        start,
        end: start + token.encode_utf16().count(),
        text: token.into(),
    };
    Some((range, mention))
}

pub fn mention(text: &str, token: &str, pasted: &[Range<usize>]) -> Option<Mention> {
    mention_span(text, token, pasted).map(|(_, mention)| mention)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picker_ranges_are_utf8_and_prompt_mentions_are_utf16() {
        for text in ["packages/@scope/x", "user@example", "🦀 @files afterwards"] {
            assert_eq!(query(text, text.len()), None);
        }
        for (text, from, token) in [
            ("🦀 ask @rev", 9, "@rev"),
            ("请看@src", 6, "@src"),
            ("(@files", 1, "@files"),
            ("@packages/@scope/x", 0, "@packages/@scope/x"),
            ("a\u{feff}@f", 4, "@f"),
            ("a\u{85}@f", 3, "@f"),
        ] {
            let end = text.len();
            assert_eq!(query(text, end), Some(Query::Mention(from..end)));
            assert_eq!(&text[from..end], token);
        }
        assert_eq!(query("🦀 @x", 2), None);
        assert_eq!(query("/test @name", 5), Some(Query::Command(0..5)));
        assert_eq!(query("/test @name", 11), Some(Query::Mention(6..11)));
        assert_eq!(
            mention("🦀 Ask @reviewer now", "@reviewer", &[]),
            Some(Mention {
                start: 7,
                end: 16,
                text: "@reviewer".into(),
            })
        );
        let text = "🦀 [Image #1] and [Image #1], ok";
        let first = text.find("[Image #1]").unwrap();
        let skipped = first..first + "[Image #1]".len();
        let second = text[skipped.end..].find("[Image #1]").unwrap() + skipped.end;
        assert_eq!(
            mention(text, "[Image #1]", &[skipped]),
            Some(Mention {
                start: text[..second].encode_utf16().count(),
                end: text[..second].encode_utf16().count() + "[Image #1]".encode_utf16().count(),
                text: "[Image #1]".into(),
            })
        );
    }
}
