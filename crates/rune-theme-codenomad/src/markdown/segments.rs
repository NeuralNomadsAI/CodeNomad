use super::{heading_font_for_level, heading_margin_for_level};
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};
use rune_kit::{
    MarkdownStyle,
    markdown::{Block, parse_cached},
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

pub(super) struct HeadingSegment {
    pub(super) range: std::ops::Range<usize>,
    pub(super) deep_level: Option<u8>,
    pub(super) top_margin: f32,
    pub(super) bottom_margin: f32,
    pub(super) code_offset: usize,
    pub(super) diff_offset: usize,
}

impl HeadingSegment {
    pub(super) fn render_source(
        &self,
        source: &str,
        references: &SegmentReferences<'_>,
        base: &MarkdownStyle,
        dark: bool,
    ) -> (String, usize, MarkdownStyle) {
        let (text, prefix) = references.prepend(source, &self.range);
        let mut style = base.clone();
        if let Some(level) = self.deep_level {
            let [top, bottom] = heading_margin_for_level(dark, level);
            style = style
                .heading_font(4, heading_font_for_level(dark, level))
                .heading_margin(4, top, bottom);
        }
        (text, prefix, style)
    }
}

fn count_rendered_blocks(blocks: &[Block], code: &mut usize, diff: &mut usize) {
    for block in blocks {
        match block {
            Block::Code(_) | Block::Mermaid(_) => *code += 1,
            Block::Diff(_) => *diff += 1,
            Block::Quote(inner) => count_rendered_blocks(inner, code, diff),
            Block::List { items, .. } => {
                for item in items {
                    count_rendered_blocks(item, code, diff);
                }
            }
            _ => {}
        }
    }
}

fn top_block_margins(dark: bool, kind: &TopBlockKind, para_bottom: f32) -> (f32, f32) {
    match kind {
        TopBlockKind::Heading(level) => {
            let [top, bottom] = heading_margin_for_level(dark, *level);
            (top, bottom)
        }
        TopBlockKind::Para => (0.0, para_bottom),
        TopBlockKind::Code => (10.0, 10.0),
        TopBlockKind::List => (8.0, 8.0),
        TopBlockKind::Quote => (0.0, 16.0),
        TopBlockKind::Rule => (14.4, 14.4),
        TopBlockKind::Table => (16.0, 16.0),
        TopBlockKind::Other => (0.0, 0.0),
    }
}

#[derive(Clone, Copy)]
enum TopBlockKind {
    Heading(u8),
    Para,
    Code,
    List,
    Quote,
    Rule,
    Table,
    Other,
}

#[derive(Default)]
pub(super) struct SegmentReferences<'a> {
    definitions: HashMap<usize, Cow<'a, str>>,
    uses: Vec<(usize, usize)>,
}

impl SegmentReferences<'_> {
    fn prepend(&self, source: &str, range: &std::ops::Range<usize>) -> (String, usize) {
        let start = self
            .uses
            .partition_point(|(offset, _)| *offset < range.start);
        let mut out = String::new();
        let mut seen = HashSet::new();
        for &(offset, definition) in &self.uses[start..] {
            if offset >= range.end {
                break;
            }
            if seen.insert(definition) {
                out.push_str(&self.definitions[&definition]);
                out.push('\n');
            }
        }
        if !out.is_empty() {
            out.push('\n');
        }
        let prefix = out.len();
        out.push_str(&source[range.clone()]);
        (out, prefix)
    }
}

fn standalone_reference(label: &str, dest: &str, title: &str) -> String {
    let mut out = String::new();
    out.push('[');
    let mut chars = label.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                out.push('\\');
                if let Some(next) = chars.next() {
                    out.push(next);
                } else {
                    out.push('\\');
                }
            }
            '[' | ']' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out.push_str("]: <");
    for ch in dest.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '\\' => out.push_str("\\\\"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\n' => out.push_str("%0A"),
            '\r' => out.push_str("%0D"),
            _ => out.push(ch),
        }
    }
    out.push('>');
    if !title.is_empty() {
        out.push_str(" \"");
        for ch in title.chars() {
            match ch {
                '&' => out.push_str("&amp;"),
                '\\' | '"' => {
                    out.push('\\');
                    out.push(ch);
                }
                '\n' | '\r' => out.push(' '),
                _ => out.push(ch),
            }
        }
        out.push('"');
    }
    out
}

/// Kit shares slot 4 for H4–H6. A separate style gives homogeneous blocks their own
/// typography. Mixed lists and quotes keep their source and share slot 4.
pub(super) fn split_deep_headings(
    source: &str,
    dark: bool,
    para_bottom: f32,
) -> Option<(Vec<HeadingSegment>, SegmentReferences<'_>)> {
    if !source.contains("#####") {
        return None;
    }
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut events = Parser::new_ext(source, options).into_offset_iter();
    let mut references = SegmentReferences::default();
    let mut blocks = Vec::new();
    let mut depth = 0usize;
    let mut current: Option<(usize, TopBlockKind, [bool; 3])> = None;
    let mut has_deep = false;
    while let Some((event, range)) = events.next() {
        match event {
            Event::Start(tag) => {
                if let Tag::Link { link_type, id, .. } | Tag::Image { link_type, id, .. } = &tag
                    && matches!(
                        link_type,
                        LinkType::Reference | LinkType::Collapsed | LinkType::Shortcut
                    )
                    && let Some(definition) = events.reference_definitions().get(id)
                {
                    references.uses.push((range.start, definition.span.start));
                    references
                        .definitions
                        .entry(definition.span.start)
                        .or_insert_with(|| {
                            let raw =
                                source[definition.span.clone()].trim_end_matches(['\r', '\n']);
                            if raw.contains('\n') {
                                Cow::Owned(standalone_reference(
                                    id,
                                    &definition.dest,
                                    definition.title.as_deref().unwrap_or(""),
                                ))
                            } else {
                                Cow::Borrowed(raw)
                            }
                        });
                }
                let heading_lv = match &tag {
                    Tag::Heading { level, .. } => Some(match level {
                        pulldown_cmark::HeadingLevel::H1 => 1,
                        pulldown_cmark::HeadingLevel::H2 => 2,
                        pulldown_cmark::HeadingLevel::H3 => 3,
                        pulldown_cmark::HeadingLevel::H4 => 4,
                        pulldown_cmark::HeadingLevel::H5 => 5,
                        pulldown_cmark::HeadingLevel::H6 => 6,
                    }),
                    _ => None,
                };
                if depth == 0 {
                    let kind = match tag {
                        Tag::Heading { .. } => TopBlockKind::Heading(heading_lv.unwrap_or(1)),
                        Tag::Paragraph => TopBlockKind::Para,
                        Tag::CodeBlock(_) => TopBlockKind::Code,
                        Tag::List(_) => TopBlockKind::List,
                        Tag::BlockQuote(_) => TopBlockKind::Quote,
                        Tag::Table(_) => TopBlockKind::Table,
                        _ => TopBlockKind::Other,
                    };
                    let line_start = source[..range.start].rfind('\n').map_or(0, |n| n + 1);
                    let start = if source[line_start..range.start]
                        .bytes()
                        .all(|b| matches!(b, b' ' | b'\t'))
                    {
                        line_start
                    } else {
                        range.start
                    };
                    current = Some((start, kind, [false; 3]));
                }
                if let (Some((_, _, headings)), Some(level @ 4..=6)) = (&mut current, heading_lv) {
                    headings[usize::from(level - 4)] = true;
                }
                depth += 1;
            }
            Event::End(_) => {
                depth = depth.saturating_sub(1);
                if depth == 0
                    && let Some((start, kind, headings)) = current.take()
                {
                    let deep_level = match headings {
                        [false, true, false] => Some(5),
                        [false, false, true] => Some(6),
                        _ => None,
                    };
                    has_deep |= deep_level.is_some();
                    blocks.push((start..range.end, kind, deep_level));
                }
            }
            Event::Rule if depth == 0 => {
                blocks.push((range, TopBlockKind::Rule, None));
            }
            _ => {}
        }
    }
    if !has_deep {
        return None;
    }

    let mut segments: Vec<HeadingSegment> = Vec::new();
    let mut code_offset = 0usize;
    let mut diff_offset = 0usize;
    let mut blocks = blocks.into_iter().peekable();
    while let Some((range, kind, deep_level)) = blocks.next() {
        if deep_level.is_some() {
            let (top_margin, bottom_margin) = top_block_margins(dark, &kind, para_bottom);
            let seg_code = code_offset;
            let seg_diff = diff_offset;
            if !matches!(kind, TopBlockKind::Heading(_)) {
                count_rendered_blocks(
                    &parse_cached(&source[range.clone()]),
                    &mut code_offset,
                    &mut diff_offset,
                );
            }
            segments.push(HeadingSegment {
                range,
                deep_level,
                top_margin,
                bottom_margin,
                code_offset: seg_code,
                diff_offset: seg_diff,
            });
        } else {
            let start = range.start;
            let (top_margin, mut bottom_margin) = top_block_margins(dark, &kind, para_bottom);
            let mut end = range.end;
            while blocks.peek().is_some_and(|(_, _, level)| level.is_none()) {
                let (range, kind, _) = blocks.next().expect("peeked Markdown block");
                end = range.end;
                bottom_margin = top_block_margins(dark, &kind, para_bottom).1;
            }
            let slice = &source[start..end];
            let seg_code = code_offset;
            let seg_diff = diff_offset;
            count_rendered_blocks(&parse_cached(slice), &mut code_offset, &mut diff_offset);
            segments.push(HeadingSegment {
                range: start..end,
                deep_level: None,
                top_margin,
                bottom_margin,
                code_offset: seg_code,
                diff_offset: seg_diff,
            });
        }
    }
    references.uses.sort_unstable();
    Some((segments, references))
}

pub(super) fn slice_matches(
    matches: &[(Vec<std::ops::Range<usize>>, rune_kit::markdown::Highlight)],
    range: &std::ops::Range<usize>,
    prefix_offset: usize,
) -> Vec<(Vec<std::ops::Range<usize>>, rune_kit::markdown::Highlight)> {
    matches
        .iter()
        .filter_map(|(spans, hl)| {
            let clipped: Vec<_> = spans
                .iter()
                .filter_map(|span| {
                    let a = span.start.max(range.start);
                    let b = span.end.min(range.end);
                    (a < b).then(|| {
                        (a - range.start + prefix_offset)..(b - range.start + prefix_offset)
                    })
                })
                .collect();
            (!clipped.is_empty()).then(|| (clipped, hl.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kit;
    use crate::markdown::{ImageSearch, code_block_index, diff_block_index, prose_with_images};
    use rune_kit::markdown::parse;

    #[test]
    fn deep_heading_splits_preserve_indices_ref_defs_streaming_fences_highlights_and_nested_levels()
    {
        let source = concat!(
            "Intro with [special][a\\]b] and [link][gt].\n\n",
            "```rust\nlet a = 1;\n```\n\n",
            "##### Level Five\n\n",
            "```diff\n-old\n+new\n```\n\n",
            "###### Level Six with [link][gt]\n\n",
            "> ##### Quoted Five\n\n",
            "```rust\nlet closed = 2;\n```\n\n",
            "[a\\]b]: https://example.test/one \"Title \\\"Quoted\\\"\"\n",
            "[gt]: https://example.test/?q=&amp;copy;\n",
            "[unused]: https://example.test/unused\n"
        );
        let (segments, ref_defs) =
            split_deep_headings(source, true, 0.0).expect("document with h5/h6 must split");
        let intro = &segments[0];
        let (slice, prefix) = ref_defs.prepend(source, &intro.range);
        assert!(
            slice[..prefix].contains("[a\\]b]: https://example.test/one \"Title \\\"Quoted\\\"\"")
        );
        let six = segments
            .iter()
            .find(|segment| segment.deep_level == Some(6))
            .unwrap();
        let (six_text, six_prefix) = ref_defs.prepend(source, &six.range);
        assert_eq!(
            &six_text[..six_prefix],
            "[gt]: https://example.test/?q=&amp;copy;\n\n"
        );
        let dest = Parser::new(&six_text).find_map(|event| match event {
            Event::Start(Tag::Link { dest_url, .. }) => Some(dest_url),
            _ => None,
        });
        assert_eq!(dest.as_deref(), Some("https://example.test/?q=&copy;"));
        assert!(
            segments.iter().any(|s| s.deep_level == Some(5)),
            "expected h5 segment"
        );
        assert!(
            segments.iter().any(|s| s.deep_level == Some(6)),
            "expected h6 segment"
        );
        let quoted_seg = segments
            .iter()
            .find(|s| source[s.range.clone()].contains("> ##### Quoted Five"))
            .expect("blockquote segment with nested h5");
        assert_eq!(
            quoted_seg.deep_level,
            Some(5),
            "homogeneous nested h5 blockquote must use deep level 5"
        );
        let diff_seg = segments
            .iter()
            .find(|s| source[s.range.clone()].contains("```diff"))
            .expect("diff block segment");
        assert_eq!(
            diff_seg.code_offset, 1,
            "code block index after first rust fence must advance across h5 split"
        );
        assert_eq!(diff_seg.diff_offset, 0);

        // Prepended reference definitions never land inside a trailing unclosed streaming code fence.
        let streaming_doc = "##### Heading\n\nSee [ref][r].\n\n[r]: https://example.test/r\n\n```rust\nlet streaming = true;";
        let (stream_segs, stream_refs) =
            split_deep_headings(streaming_doc, true, 0.0).expect("streaming h5 doc splits");
        let last_seg = stream_segs.last().unwrap();
        let (last_slice, prefix_len) = stream_refs.prepend(streaming_doc, &last_seg.range);
        assert!(
            last_slice.ends_with("let streaming = true;"),
            "reference definitions must never be appended into an unclosed streaming code fence: {last_slice:?}"
        );
        // Search highlight offset adjusts cleanly when reference definitions are prepended.
        let needle_start = streaming_doc.find("streaming").unwrap();
        let needle_end = needle_start + "streaming".len();
        let shifted = slice_matches(
            &[(
                std::iter::once(needle_start..needle_end).collect(),
                rune_kit::markdown::Highlight::new(),
            )],
            &last_seg.range,
            prefix_len,
        );
        assert_eq!(shifted.len(), 1);
        let shifted_range = &shifted[0].0[0];
        assert_eq!(&last_slice[shifted_range.clone()], "streaming");
        assert!(
            slice_matches(
                &[(
                    std::iter::once(0..1).collect(),
                    rune_kit::markdown::Highlight::new()
                )],
                &last_seg.range,
                prefix_len,
            )
            .is_empty()
        );

        // Verify rendered prose uses one unified selection group and preserves block indices.
        let code_indices = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let diff_indices = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let doc = "```rust\nlet a = 1;\n```\n\n##### Five\n\n```rust\nlet b = 2;\n```\n\n```diff\n-a\n+b\n```\n\n###### Six";
        type Seen = std::rc::Rc<std::cell::RefCell<Vec<usize>>>;
        let mut rt = rune::Runtime::new(
            (doc, code_indices.clone(), diff_indices.clone()),
            |(doc, code_seen, diff_seen): &(&str, Seen, Seen), cx| {
                let code_seen = code_seen.clone();
                let diff_seen = diff_seen.clone();
                crate::layout::render(cx, |_| {
                    prose_with_images(
                        doc,
                        false,
                        false,
                        false,
                        None,
                        |_: &mut (&str, Seen, Seen), _, _| {},
                        |_: &mut (&str, Seen, Seen), _, _, _| {},
                        |_| None,
                        |_, _| false,
                        move |el, frame| {
                            code_seen.borrow_mut().push(code_block_index(frame.index));
                            el
                        },
                        move |el, frame| {
                            diff_seen.borrow_mut().push(diff_block_index(frame.index));
                            el
                        },
                        &|_, _| None,
                        &|_| ImageSearch::Inline,
                        |_| None,
                        |el, _, _| el,
                    )
                })
            },
            (720.0, 600.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert_eq!(*code_indices.borrow(), vec![0, 1]);
        assert_eq!(*diff_indices.borrow(), vec![0]);

        // Indented code blocks after h5 keep their 4-space indent so they stay Block::Code
        // and advance code_offset for following code fences.
        let indented_doc = "##### Five\n\n    let indented = 1;\n\n```rust\nlet fenced = 2;\n```";
        let (indented_segs, _) =
            split_deep_headings(indented_doc, true, 0.0).expect("indented doc splits");
        assert_eq!(indented_segs.len(), 2);
        let after_h5 = &indented_doc[indented_segs[1].range.clone()];
        assert!(
            after_h5.starts_with("    let indented = 1;"),
            "indented code block must keep its 4-space prefix: {after_h5:?}"
        );
        let mut parsed_codes = 0usize;
        let mut parsed_diffs = 0usize;
        count_rendered_blocks(&parse(after_h5), &mut parsed_codes, &mut parsed_diffs);
        assert_eq!(parsed_codes, 2);

        // Reference destinations containing backslashes (including trailing \) round-trip safely.
        let backslash_doc = "##### Five\n\n[a][r1] and [b][r2]\n\n[r1]: <https://example.test/path\\\\>\n[r2]: <https://example.test/a\\\\!b\\\\c>\n";
        let (bs_segs, bs_refs) =
            split_deep_headings(backslash_doc, true, 0.0).expect("backslash ref doc splits");
        let (rebuilt, _) = bs_refs.prepend(backslash_doc, &bs_segs[1].range);
        let rebuilt_parser = Parser::new_ext(
            &rebuilt,
            Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS,
        );
        let defs = rebuilt_parser.reference_definitions();
        assert_eq!(
            defs.get("r1").map(|d| d.dest.as_ref()),
            Some("https://example.test/path\\")
        );
        assert_eq!(
            defs.get("r2").map(|d| d.dest.as_ref()),
            Some("https://example.test/a\\!b\\c")
        );
    }

    #[test]
    fn mixed_nested_headings_keep_the_original_markdown_and_container() {
        let style = MarkdownStyle::from_kit(&kit(true));
        for nested in [
            "> #### Four\n> ##### Five\n> ###### Six",
            "- ##### Five\n- ###### Six",
        ] {
            let source = format!("##### Title\n\n{nested}");
            let (segments, refs) = split_deep_headings(&source, true, 0.0).unwrap();
            let [_, segment] = segments.as_slice() else {
                panic!("split a mixed nested container")
            };
            assert_eq!(segment.deep_level, None);
            let (rendered, _, _) = segment.render_source(&source, &refs, &style, true);
            assert_eq!(rendered, nested);
            assert_eq!(parse(&rendered).len(), 1);
        }
    }
}
