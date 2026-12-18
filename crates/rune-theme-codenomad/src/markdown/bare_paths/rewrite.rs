use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::{borrow::Cow, ops::Range};

use super::{
    CollectedBarePath,
    scan::{bare_path_candidates, inline_code_candidate},
};

pub(super) fn markdown_options() -> Options {
    Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS
}

enum MarkdownSegment<'a> {
    TextRun(Range<usize>),
    InlineCode(Range<usize>, &'a str),
}

fn walk_markdown_segments(source: &str, mut on_segment: impl FnMut(MarkdownSegment<'_>)) {
    let mut code_block_depth = 0usize;
    let mut link_depth = 0usize;
    let mut image_depth = 0usize;
    let mut text_run: Option<Range<usize>> = None;

    let flush = |run: &mut Option<Range<usize>>, cb: &mut dyn FnMut(MarkdownSegment<'_>)| {
        if let Some(range) = run.take() {
            cb(MarkdownSegment::TextRun(range));
        }
    };

    for (event, range) in Parser::new_ext(source, markdown_options()).into_offset_iter() {
        match event {
            Event::Start(Tag::CodeBlock(_)) => {
                flush(&mut text_run, &mut on_segment);
                code_block_depth += 1;
            }
            Event::End(TagEnd::CodeBlock) => {
                flush(&mut text_run, &mut on_segment);
                code_block_depth = code_block_depth.saturating_sub(1);
            }
            Event::Start(Tag::Link { .. }) => {
                flush(&mut text_run, &mut on_segment);
                link_depth += 1;
            }
            Event::End(TagEnd::Link) => {
                flush(&mut text_run, &mut on_segment);
                link_depth = link_depth.saturating_sub(1);
            }
            Event::Start(Tag::Image { .. }) => {
                flush(&mut text_run, &mut on_segment);
                image_depth += 1;
            }
            Event::End(TagEnd::Image) => {
                flush(&mut text_run, &mut on_segment);
                image_depth = image_depth.saturating_sub(1);
            }
            Event::Text(text) if code_block_depth == 0 && link_depth == 0 && image_depth == 0 => {
                let verbatim = source
                    .get(range.clone())
                    .is_some_and(|slice| slice == text.as_ref());
                if verbatim {
                    match &mut text_run {
                        Some(current) if current.end == range.start => current.end = range.end,
                        _ => {
                            flush(&mut text_run, &mut on_segment);
                            text_run = Some(range);
                        }
                    }
                } else {
                    flush(&mut text_run, &mut on_segment);
                }
            }
            Event::Code(code) if code_block_depth == 0 && link_depth == 0 && image_depth == 0 => {
                flush(&mut text_run, &mut on_segment);
                on_segment(MarkdownSegment::InlineCode(range, &code));
            }
            _ => {
                flush(&mut text_run, &mut on_segment);
            }
        }
    }
    flush(&mut text_run, &mut on_segment);
}

/// Collects every bare-path reading in `source` outside fenced/indented code blocks, existing
/// links, and images. While `streaming`, prose tokens touching the trailing edge of `source`
/// are skipped so incomplete tokens never trigger speculative directory listings.
pub fn collect_markdown_candidates(source: &str, streaming: bool) -> Vec<CollectedBarePath> {
    if !source.contains(['.', '/', '\\']) {
        return Vec::new();
    }
    let mut out = Vec::new();
    walk_markdown_segments(source, |segment| match segment {
        MarkdownSegment::TextRun(run) => {
            let slice = &source[run.clone()];
            if !slice.contains(['.', '/', '\\']) {
                return;
            }
            for candidate in bare_path_candidates(slice) {
                if streaming && run.start + candidate.raw_end == source.len() {
                    continue;
                }
                if let Some(integral) = candidate.integral {
                    out.push(CollectedBarePath {
                        href: integral.href,
                        path: integral.path,
                        anchor: integral.anchor,
                        inline: false,
                    });
                }
                for piece in candidate.pieces {
                    out.push(CollectedBarePath {
                        href: piece.href,
                        path: piece.path,
                        anchor: piece.anchor,
                        inline: false,
                    });
                }
            }
        }
        MarkdownSegment::InlineCode(_range, code) => {
            if let Some(piece) = inline_code_candidate(code) {
                out.push(CollectedBarePath {
                    href: piece.href,
                    path: piece.path,
                    anchor: piece.anchor,
                    inline: true,
                });
            }
        }
    });
    out
}

fn push_escaped_link_label(out: &mut String, label: &str) {
    for ch in label.chars() {
        if matches!(
            ch,
            '\\' | '[' | ']' | '*' | '_' | '~' | '`' | '|' | '<' | '>'
        ) {
            out.push('\\');
        }
        out.push(ch);
    }
}

fn push_escaped_link_dest(out: &mut String, dest: &str) {
    out.push('<');
    for ch in dest.chars() {
        match ch {
            '<' => out.push_str("%3C"),
            '>' => out.push_str("%3E"),
            '|' => out.push_str("%7C"),
            '\\' => out.push_str("\\\\"),
            ' ' => out.push_str("%20"),
            '\n' | '\r' | '\t' => {}
            _ => out.push(ch),
        }
    }
    out.push('>');
}

/// Rewrites verified bare paths in prose and inline code spans of `source` into Markdown links,
/// skipping fenced/indented code blocks, existing links, and images.
///
/// `resolve(href, is_inline)` returns `Some(dest_href)` when the path is confirmed to exist.
pub fn rewrite_markdown<'a>(
    source: &'a str,
    resolve: &dyn Fn(&str, bool) -> Option<String>,
) -> Cow<'a, str> {
    if !source.contains(['.', '/', '\\']) {
        return Cow::Borrowed(source);
    }
    let mut replacements: Vec<(Range<usize>, String)> = Vec::new();
    walk_markdown_segments(source, |segment| match segment {
        MarkdownSegment::TextRun(run) => {
            let slice = &source[run.clone()];
            if !slice.contains(['.', '/', '\\']) {
                return;
            }
            for candidate in bare_path_candidates(slice) {
                if let Some(integral) = candidate.integral
                    && let Some(dest) = resolve(&integral.href, false)
                {
                    let mut link = String::with_capacity(integral.href.len() + dest.len() + 8);
                    link.push('[');
                    push_escaped_link_label(&mut link, &integral.href);
                    link.push_str("](");
                    push_escaped_link_dest(&mut link, &dest);
                    link.push(')');
                    replacements.push((run.start + integral.start..run.start + integral.end, link));
                    continue;
                }
                for piece in candidate.pieces {
                    if let Some(dest) = resolve(&piece.href, false) {
                        let mut link = String::with_capacity(piece.href.len() + dest.len() + 8);
                        link.push('[');
                        push_escaped_link_label(&mut link, &piece.href);
                        link.push_str("](");
                        push_escaped_link_dest(&mut link, &dest);
                        link.push(')');
                        replacements.push((run.start + piece.start..run.start + piece.end, link));
                    }
                }
            }
        }
        MarkdownSegment::InlineCode(range, code) => {
            if let Some(piece) = inline_code_candidate(code)
                && let Some(dest) = resolve(&piece.href, true)
                && let Some(raw_code) = source.get(range.clone())
            {
                let mut link = String::with_capacity(raw_code.len() + dest.len() + 8);
                link.push('[');
                link.push_str(raw_code);
                link.push_str("](");
                push_escaped_link_dest(&mut link, &dest);
                link.push(')');
                replacements.push((range, link));
            }
        }
    });
    if replacements.is_empty() {
        return Cow::Borrowed(source);
    }
    let mut out = String::with_capacity(source.len() + replacements.len() * 16);
    let mut cursor = 0usize;
    for (range, replacement) in replacements {
        if range.start < cursor {
            continue;
        }
        let gap = &source[cursor..range.start];
        // A new `[` after an unescaped `!` would turn the link into an image.
        if let Some(prefix) = gap.strip_suffix('!')
            && prefix
                .bytes()
                .rev()
                .take_while(|&b| b == b'\\')
                .count()
                .is_multiple_of(2)
        {
            out.push_str(prefix);
            out.push_str("\\!");
        } else {
            out.push_str(gap);
        }
        out.push_str(&replacement);
        cursor = range.end;
    }
    out.push_str(&source[cursor..]);
    Cow::Owned(out)
}
