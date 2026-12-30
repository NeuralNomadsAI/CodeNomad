use super::Item;
use codenomad_client::{files::EntryKind, prompt_catalogue::ProjectMatch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineRange {
    pub(in crate::composer) start: u32,
    pub(in crate::composer) end: u32,
}

impl LineRange {
    pub(in crate::composer) fn suffix(self) -> String {
        if self.start == self.end {
            format!("#{}", self.start)
        } else {
            format!("#{}-{}", self.start, self.end)
        }
    }

    pub(in crate::composer) fn display_label(self, name: &str) -> String {
        let start = self.start.to_string();
        let locale = crate::strings::locale();
        if self.start == self.end {
            rune_theme_codenomad::catalogue::format(
                locale,
                "unifiedPicker.fileRange.single",
                &[("name", name), ("start", start.as_str())],
            )
        } else {
            let end = self.end.to_string();
            rune_theme_codenomad::catalogue::format(
                locale,
                "unifiedPicker.fileRange.span",
                &[
                    ("name", name),
                    ("start", start.as_str()),
                    ("end", end.as_str()),
                ],
            )
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum MentionQuery<'a> {
    Plain(&'a str),
    Range {
        search: &'a str,
        full: &'a str,
        range: LineRange,
    },
    InvalidRange(&'a str),
}

impl<'a> MentionQuery<'a> {
    pub(super) fn search_query(self) -> &'a str {
        match self {
            Self::Plain(query) | Self::InvalidRange(query) => query,
            Self::Range { search, .. } => search,
        }
    }
}

pub(super) fn parse(draft: &str) -> MentionQuery<'_> {
    let Some((base, tail)) = draft.rsplit_once('#') else {
        return MentionQuery::Plain(draft);
    };
    let trimmed_base = normalized_query(base);
    if trimmed_base.is_empty() || trimmed_base == "." || trimmed_base.ends_with('/') {
        return if looks_like_range_attempt(tail) {
            MentionQuery::InvalidRange(draft)
        } else {
            MentionQuery::Plain(draft)
        };
    }
    if let Some(range) = parse_range(tail) {
        return MentionQuery::Range {
            search: base,
            full: draft,
            range,
        };
    }
    if looks_like_range_attempt(tail) {
        MentionQuery::InvalidRange(draft)
    } else {
        MentionQuery::Plain(draft)
    }
}

pub(super) fn push_file_entries(file: &ProjectMatch, query: MentionQuery<'_>, out: &mut Vec<Item>) {
    let path = file.path.trim_end_matches('/');
    match query {
        MentionQuery::Plain(raw) => {
            let full = normalized_query(raw);
            if full.contains('#') && path.matches('#').count() < full.matches('#').count() {
                return;
            }
            out.push(Item::File(file.clone()));
        }
        MentionQuery::InvalidRange(raw) => {
            if substring_match(path, raw) {
                out.push(Item::File(file.clone()));
            }
        }
        MentionQuery::Range { full, range, .. } => {
            let exact = exact_literal_match(path, full);
            let substring = !exact && substring_match(path, full);
            if file.kind == EntryKind::Directory {
                if exact || substring {
                    out.push(Item::File(file.clone()));
                }
                return;
            }
            if exact {
                out.push(Item::File(file.clone()));
                out.push(Item::FileRange(file.clone(), range));
            } else if substring {
                out.push(Item::FileRange(file.clone(), range));
                out.push(Item::File(file.clone()));
            } else {
                out.push(Item::FileRange(file.clone(), range));
            }
        }
    }
}

fn parse_line(raw: &str) -> Option<u32> {
    if raw.is_empty() || raw.starts_with('0') || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u32>().ok().filter(|&line| line >= 1)
}

fn parse_range(tail: &str) -> Option<LineRange> {
    if let Some((start, end)) = tail.split_once('-') {
        let start = parse_line(start)?;
        let end = parse_line(end)?;
        (start <= end).then_some(LineRange { start, end })
    } else {
        let line = parse_line(tail)?;
        Some(LineRange {
            start: line,
            end: line,
        })
    }
}

fn looks_like_range_attempt(tail: &str) -> bool {
    tail.is_empty()
        || tail
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b'+'))
}

fn normalized_query(raw: &str) -> &str {
    raw.trim().trim_start_matches("./")
}

fn exact_literal_match(path: &str, raw_query: &str) -> bool {
    let query = normalized_query(raw_query);
    if query.is_empty() {
        return false;
    }
    let basename = path.rsplit('/').next().unwrap_or(path);
    codenomad_client::eq_lowercase(path, query) || codenomad_client::eq_lowercase(basename, query)
}

fn substring_match(path: &str, raw_query: &str) -> bool {
    let query = normalized_query(raw_query);
    if query.is_empty() {
        return false;
    }
    if path.is_ascii() && query.is_ascii() {
        path.as_bytes()
            .windows(query.len())
            .any(|w| w.eq_ignore_ascii_case(query.as_bytes()))
    } else {
        path.to_lowercase().contains(&query.to_lowercase())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(path: &str) -> ProjectMatch {
        ProjectMatch {
            path: path.into(),
            kind: EntryKind::File,
        }
    }

    fn dir(path: &str) -> ProjectMatch {
        ProjectMatch {
            path: path.into(),
            kind: EntryKind::Directory,
        }
    }

    fn resolved(entry: &ProjectMatch, draft: &str) -> Vec<Item> {
        let mut out = Vec::new();
        push_file_entries(entry, parse(draft), &mut out);
        out
    }

    #[test]
    fn parses_positive_inclusive_ranges_and_rejects_malformed_or_overflowing_bounds() {
        assert_eq!(
            parse("src/main.rs#7"),
            MentionQuery::Range {
                search: "src/main.rs",
                full: "src/main.rs#7",
                range: LineRange { start: 7, end: 7 },
            }
        );
        assert_eq!(
            parse("./src/main.rs#10-25"),
            MentionQuery::Range {
                search: "./src/main.rs",
                full: "./src/main.rs#10-25",
                range: LineRange { start: 10, end: 25 },
            }
        );
        assert_eq!(
            parse("notes#v2.md#7-7"),
            MentionQuery::Range {
                search: "notes#v2.md",
                full: "notes#v2.md#7-7",
                range: LineRange { start: 7, end: 7 },
            }
        );
        assert_eq!(
            parse("huge.log#4294967295"),
            MentionQuery::Range {
                search: "huge.log",
                full: "huge.log#4294967295",
                range: LineRange {
                    start: u32::MAX,
                    end: u32::MAX,
                },
            }
        );
        assert_eq!(LineRange { start: 7, end: 7 }.suffix(), "#7");
        assert_eq!(LineRange { start: 10, end: 25 }.suffix(), "#10-25");

        for invalid in [
            "src/main.rs#",
            "src/main.rs#0",
            "src/main.rs#07",
            "src/main.rs#0-5",
            "src/main.rs#5-0",
            "src/main.rs#10-5",
            "src/main.rs#10-",
            "src/main.rs#-5",
            "src/main.rs#+5",
            "src/main.rs#10-25-30",
            "src/main.rs#4294967296",
            "src/main.rs#999999999999999999999",
            "#123",
            ".#10",
            "./#10-25",
            "src/#10-25",
        ] {
            assert_eq!(
                parse(invalid),
                MentionQuery::InvalidRange(invalid),
                "{invalid}"
            );
        }
        for plain in [
            "src/main.rs",
            "a #%.txt",
            "a#1/b.rs",
            "src/main.rs#abc",
            "src/main.rs#10-abc",
        ] {
            assert_eq!(parse(plain), MentionQuery::Plain(plain), "{plain}");
        }
    }

    #[test]
    fn distinguishes_exact_literal_substring_and_ranged_candidates_explicitly() {
        let exact_file = file("dir/foo#7");
        let range7 = LineRange { start: 7, end: 7 };
        // Exact basename/path equality puts the literal entry first and also exposes the ranged entry.
        assert_eq!(
            resolved(&exact_file, "foo#7"),
            vec![
                Item::File(exact_file.clone()),
                Item::FileRange(exact_file.clone(), range7),
            ]
        );
        // Substring-only match puts the ranged entry first and keeps the literal file distinct.
        let sub_file = file("dir/foo#70.rs");
        assert_eq!(
            resolved(&sub_file, "foo#7"),
            vec![
                Item::FileRange(sub_file.clone(), range7),
                Item::File(sub_file.clone()),
            ]
        );
        // Explicit second `#7` has no ambiguity: only the ranged entry appears.
        assert_eq!(
            resolved(&exact_file, "dir/foo#7#7"),
            vec![Item::FileRange(exact_file.clone(), range7)]
        );
        // Ordinary files expose only the ranged entry.
        let normal = file("src/main.rs");
        assert_eq!(
            resolved(&normal, "main#7"),
            vec![Item::FileRange(normal.clone(), range7)]
        );
        // Directories never get a ranged entry; real `#7` directories stay literal.
        assert!(resolved(&dir("src"), "src#10-25").is_empty());
        let hash_dir = dir("dir#7");
        assert_eq!(
            resolved(&hash_dir, "dir#7"),
            vec![Item::File(hash_dir.clone())]
        );
        assert!(resolved(&hash_dir, "dir#7#7").is_empty());
        // Invalid ranges never expose unrelated files.
        assert!(resolved(&normal, "src/main.rs#10-5").is_empty());
        assert!(resolved(&normal, "src/main.rs#abc").is_empty());
        assert!(resolved(&file("foo#1.rs"), "foo#1.rs#10-5").is_empty());
        assert_eq!(resolved(&exact_file, "#7"), vec![Item::File(exact_file)]);
        assert!(resolved(&normal, "#7").is_empty());
    }

    #[test]
    fn display_label_preserves_literal_placeholder_tokens_in_filenames() {
        crate::strings::with_locale("en", || {
            let single = LineRange { start: 7, end: 7 };
            assert_eq!(
                single.display_label("guide-{start}.rs"),
                "guide-{start}.rs · line 7"
            );
            assert_eq!(single.display_label("guide-7.rs"), "guide-7.rs · line 7");
            assert_ne!(
                single.display_label("guide-{start}.rs"),
                single.display_label("guide-7.rs")
            );

            let span = LineRange { start: 10, end: 25 };
            assert_eq!(
                span.display_label("guide-{start}-{end}.rs"),
                "guide-{start}-{end}.rs · lines 10 to 25"
            );
            assert_ne!(
                span.display_label("guide-{start}-{end}.rs"),
                span.display_label("guide-10-25.rs")
            );
        });
    }
}
