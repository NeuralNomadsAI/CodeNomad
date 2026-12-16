#[cfg(test)]
use super::normalize::literal_breaks;
use super::normalize::literal_breaks_with_images;
use pulldown_cmark::{Event, Options, Parser, Tag};
use rune_kit::markdown::{Block, parse_cached};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiftedImage {
    pub src: String,
    pub alt: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImageSearch {
    /// Keep the image's alt text in prose search (non-lifted or unresolved images).
    Inline,
    /// Rendered image pixels: omit highlight spans while keeping its accessible label discoverable
    /// for visibility checks.
    Hidden { label: String },
    /// Match against a custom fallback label rendered by `image_frame`.
    Fallback { key: String, label: String },
}

#[cfg(test)]
pub(super) fn prose_has_match(source: &str, query: crate::timeline::search::Query<'_>) -> bool {
    let source = literal_breaks(source);
    let (ranges, active_image, unhighlighted_image) =
        prose_ranges_with_images(&source, query, 1, &|_| ImageSearch::Inline);
    !ranges.is_empty() || active_image.is_some() || unhighlighted_image
}

pub fn prose_has_match_with_images(
    source: &str,
    truncated: bool,
    query: crate::timeline::search::Query<'_>,
    fallback_label: &dyn Fn(&str, bool) -> Option<String>,
    image_search_text: &dyn Fn(&str) -> ImageSearch,
) -> bool {
    let source = literal_breaks_with_images(source, truncated, fallback_label);
    let (ranges, active_image, unhighlighted_image) =
        prose_ranges_with_images(&source, query, 1, image_search_text);
    !ranges.is_empty() || active_image.is_some() || unhighlighted_image
}

pub fn prose_has_highlight_with_images(
    source: &str,
    truncated: bool,
    query: crate::timeline::search::Query<'_>,
    fallback_label: &dyn Fn(&str, bool) -> Option<String>,
    image_search_text: &dyn Fn(&str) -> ImageSearch,
) -> bool {
    let source = literal_breaks_with_images(source, truncated, fallback_label);
    let (ranges, active_image, _) = prose_ranges_with_images(&source, query, 1, image_search_text);
    !ranges.is_empty() || active_image.is_some()
}

/// Returns every lifted `Block::Image` occurrence and its normalized plain alt text in document
/// order. Non-liftable and nested images are flattened before parsing so discovery, search and
/// rendering share the same block order and fallback labels.
pub fn prose_lifted_images(source: &str, truncated: bool) -> Vec<LiftedImage> {
    fn collect(
        blocks: &[Block],
        alts: &mut std::collections::HashMap<String, std::collections::VecDeque<String>>,
        found: &mut Vec<LiftedImage>,
    ) {
        for block in blocks {
            match block {
                Block::Image { src, alt, .. } => {
                    let normalized_alt = alts
                        .get_mut(src)
                        .and_then(std::collections::VecDeque::pop_front)
                        .unwrap_or_else(|| alt.clone());
                    found.push(LiftedImage {
                        src: src.clone(),
                        alt: normalized_alt,
                    });
                }
                Block::Quote(items) => collect(items, alts, found),
                Block::List { items, .. } => {
                    for item in items {
                        collect(item, alts, found);
                    }
                }
                _ => {}
            }
        }
    }
    if !source.contains("![") {
        return Vec::new();
    }
    let normalized = literal_breaks_with_images(source, truncated, &|_, liftable| {
        (!liftable).then(String::new)
    });
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut alts: std::collections::HashMap<String, std::collections::VecDeque<String>> =
        std::collections::HashMap::new();
    let mut depth = 0usize;
    let mut current_src = String::new();
    let mut current_alt = String::new();
    for event in Parser::new_ext(&normalized, options) {
        if depth > 0 {
            match event {
                Event::Start(Tag::Image { .. }) => depth += 1,
                Event::End(pulldown_cmark::TagEnd::Image) => {
                    depth -= 1;
                    if depth == 0 {
                        alts.entry(std::mem::take(&mut current_src))
                            .or_default()
                            .push_back(std::mem::take(&mut current_alt));
                    }
                }
                Event::Text(text)
                | Event::Code(text)
                | Event::InlineHtml(text)
                | Event::Html(text) => current_alt.push_str(&text),
                Event::SoftBreak | Event::HardBreak => current_alt.push(' '),
                _ => {}
            }
            continue;
        }
        if let Event::Start(Tag::Image { dest_url, .. }) = event
            && !dest_url.is_empty()
        {
            depth = 1;
            current_src.clear();
            current_src.push_str(&dest_url);
            current_alt.clear();
        }
    }
    let mut found = Vec::new();
    let blocks = parse_cached(&normalized);
    collect(&blocks, &mut alts, &mut found);
    found
}

#[cfg(test)]
pub(super) fn prose_ranges(
    source: &str,
    query: crate::timeline::search::Query<'_>,
    limit: usize,
) -> Vec<Vec<std::ops::Range<usize>>> {
    prose_ranges_with_images(source, query, limit, &|_| ImageSearch::Inline).0
}

pub(super) fn prose_ranges_with_images(
    source: &str,
    query: crate::timeline::search::Query<'_>,
    limit: usize,
    image_search_text: &dyn Fn(&str) -> ImageSearch,
) -> (Vec<Vec<std::ops::Range<usize>>>, Option<String>, bool) {
    if limit == 0 || source.is_empty() {
        return (Vec::new(), None, false);
    }
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    const MAX_SPANS: usize = 2_048;
    let mut out = Vec::new();
    let mut first_image_hit: Option<String> = None;
    let mut unhighlighted_image_match = false;
    let mut total_spans = 0usize;
    let mut blocks = 0usize;
    let mut rendered = String::new();
    // (rendered_start, rendered_end, source_start, source_end, verbatim)
    let mut map: Vec<(usize, usize, usize, usize, bool)> = Vec::new();
    let flush = |rendered: &mut String,
                 map: &mut Vec<(usize, usize, usize, usize, bool)>,
                 out: &mut Vec<Vec<std::ops::Range<usize>>>,
                 total_spans: &mut usize,
                 blocks: &mut usize| {
        if rendered.is_empty() {
            map.clear();
            return;
        }
        *blocks += 1;
        if out.len() >= limit || (!out.is_empty() && *total_spans >= MAX_SPANS) {
            rendered.clear();
            map.clear();
            return;
        }
        let mut cursor = 0usize;
        for hit in query.ranges(rendered, limit - out.len()) {
            while cursor < map.len() && map[cursor].1 <= hit.start {
                cursor += 1;
            }
            let mut spans: Vec<std::ops::Range<usize>> = Vec::new();
            let mut idx = cursor;
            while let Some(&(r_start, r_end, s_start, s_end, verbatim)) = map.get(idx) {
                if r_start >= hit.end {
                    break;
                }
                let a = hit.start.max(r_start);
                let b = hit.end.min(r_end);
                if a < b {
                    let span = if verbatim {
                        (s_start + (a - r_start))..(s_start + (b - r_start))
                    } else {
                        s_start..s_end
                    };
                    if let Some(prev) = spans.last_mut().filter(|prev| prev.end >= span.start) {
                        prev.end = prev.end.max(span.end);
                    } else {
                        spans.push(span);
                    }
                }
                idx += 1;
            }
            if !spans.is_empty() {
                if !out.is_empty() && total_spans.saturating_add(spans.len()) > MAX_SPANS {
                    break;
                }
                *total_spans = total_spans.saturating_add(spans.len());
                out.push(spans);
                if out.len() >= limit || *total_spans >= MAX_SPANS {
                    break;
                }
            }
        }
        rendered.clear();
        map.clear();
    };
    let mut non_liftable_depth = 0usize;
    let mut skipped_image_depth = 0usize;
    let mut skipped_image_fallback: Option<(String, String)> = None;
    let mut skipped_image_collect_alt = false;
    let mut skipped_image_alt = String::new();
    for (event, range) in Parser::new_ext(source, options).into_offset_iter() {
        if skipped_image_depth > 0 {
            match event {
                Event::Start(Tag::Image { .. }) => skipped_image_depth += 1,
                Event::End(pulldown_cmark::TagEnd::Image) => {
                    skipped_image_depth = skipped_image_depth.saturating_sub(1);
                    if skipped_image_depth == 0 {
                        if let Some((slot_key, label)) = skipped_image_fallback.take() {
                            if out.is_empty() && first_image_hit.is_none() && query.matches(&label)
                            {
                                first_image_hit = Some(slot_key);
                                if limit == 1 {
                                    break;
                                }
                            }
                        } else if skipped_image_collect_alt {
                            if !unhighlighted_image_match
                                && !skipped_image_alt.is_empty()
                                && query.matches(&skipped_image_alt)
                            {
                                unhighlighted_image_match = true;
                            }
                            skipped_image_alt.clear();
                            skipped_image_collect_alt = false;
                        }
                    }
                }
                Event::Text(ref text)
                | Event::Code(ref text)
                | Event::InlineHtml(ref text)
                | Event::Html(ref text)
                    if skipped_image_collect_alt =>
                {
                    skipped_image_alt.push_str(text);
                }
                Event::SoftBreak | Event::HardBreak if skipped_image_collect_alt => {
                    skipped_image_alt.push(' ');
                }
                _ => {}
            }
            continue;
        }
        match event {
            Event::Start(Tag::Image { ref dest_url, .. })
                if !dest_url.is_empty() && non_liftable_depth == 0 =>
            {
                flush(
                    &mut rendered,
                    &mut map,
                    &mut out,
                    &mut total_spans,
                    &mut blocks,
                );
                if limit == 1 && !out.is_empty() {
                    break;
                }
                skipped_image_depth = 1;
                match image_search_text(dest_url) {
                    ImageSearch::Inline => {
                        skipped_image_fallback = None;
                        skipped_image_collect_alt = true;
                        skipped_image_alt.clear();
                    }
                    ImageSearch::Hidden { label } => {
                        skipped_image_fallback = None;
                        skipped_image_collect_alt = false;
                        if !unhighlighted_image_match && !label.is_empty() && query.matches(&label)
                        {
                            unhighlighted_image_match = true;
                        }
                    }
                    ImageSearch::Fallback { key, label } => {
                        skipped_image_fallback = Some((key, label));
                        skipped_image_collect_alt = false;
                    }
                }
            }
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. }) => {
                non_liftable_depth += 1;
            }
            Event::End(
                pulldown_cmark::TagEnd::Emphasis
                | pulldown_cmark::TagEnd::Strong
                | pulldown_cmark::TagEnd::Strikethrough
                | pulldown_cmark::TagEnd::Link,
            ) => {
                non_liftable_depth = non_liftable_depth.saturating_sub(1);
            }
            Event::Text(ref text) | Event::Code(ref text) => {
                if text.is_empty() {
                    continue;
                }
                let r_start = rendered.len();
                rendered.push_str(text);
                let src_slice = source.get(range.clone()).unwrap_or_default();
                if matches!(event, Event::Code(_)) {
                    let ticks = src_slice.bytes().take_while(|&b| b == b'`').count();
                    let inner_start = range.start + ticks;
                    let inner = src_slice
                        .get(ticks..src_slice.len().saturating_sub(ticks))
                        .unwrap_or(src_slice);
                    if let Some(off) = inner.find(text.as_ref()) {
                        let start = inner_start + off;
                        map.push((r_start, rendered.len(), start, start + text.len(), true));
                    } else if let Some(runs) = map_inline_code(inner, inner_start, text.as_ref()) {
                        for (rel_r0, rel_r1, s0, s1) in runs {
                            let verbatim = (rel_r1 - rel_r0) == (s1 - s0)
                                && source.get(s0..s1) == text.get(rel_r0..rel_r1);
                            map.push((r_start + rel_r0, r_start + rel_r1, s0, s1, verbatim));
                        }
                    } else {
                        map.push((r_start, rendered.len(), range.start, range.end, false));
                    }
                } else {
                    let verbatim =
                        source.get(range.start..range.start + text.len()) == Some(text.as_ref());
                    let (s_start, s_end) = if verbatim {
                        (range.start, range.start + text.len())
                    } else {
                        (range.start, range.end)
                    };
                    map.push((r_start, rendered.len(), s_start, s_end, verbatim));
                }
            }
            Event::SoftBreak => rendered.push(' '),
            Event::HardBreak => rendered.push('\n'),
            Event::Start(Tag::Heading { .. } | Tag::TableCell) => {
                non_liftable_depth += 1;
                flush(
                    &mut rendered,
                    &mut map,
                    &mut out,
                    &mut total_spans,
                    &mut blocks,
                );
                if limit == 1 && !out.is_empty() {
                    break;
                }
            }
            Event::End(pulldown_cmark::TagEnd::Heading(_) | pulldown_cmark::TagEnd::TableCell) => {
                non_liftable_depth = non_liftable_depth.saturating_sub(1);
                flush(
                    &mut rendered,
                    &mut map,
                    &mut out,
                    &mut total_spans,
                    &mut blocks,
                );
                if limit == 1 && !out.is_empty() {
                    break;
                }
            }
            Event::Start(
                Tag::Paragraph
                | Tag::List(_)
                | Tag::Item
                | Tag::CodeBlock(_)
                | Tag::BlockQuote(_)
                | Tag::Table(_)
                | Tag::TableRow,
            )
            | Event::End(
                pulldown_cmark::TagEnd::Paragraph
                | pulldown_cmark::TagEnd::Item
                | pulldown_cmark::TagEnd::CodeBlock,
            ) => {
                flush(
                    &mut rendered,
                    &mut map,
                    &mut out,
                    &mut total_spans,
                    &mut blocks,
                );
                if limit == 1 && !out.is_empty() {
                    break;
                }
            }
            _ => {}
        }
    }
    flush(
        &mut rendered,
        &mut map,
        &mut out,
        &mut total_spans,
        &mut blocks,
    );
    if limit > 1 {
        out.truncate((16_384 / blocks.max(1)).clamp(1, limit));
    }
    (out, first_image_hit, unhighlighted_image_match)
}

fn map_inline_code(
    inner: &str,
    inner_start: usize,
    text: &str,
) -> Option<Vec<(usize, usize, usize, usize)>> {
    let try_from = |mut si: usize| {
        let ib = inner.as_bytes();
        let tb = text.as_bytes();
        let mut ti = 0;
        let mut runs = Vec::new();
        while ti < tb.len() {
            if si >= ib.len() {
                return None;
            }
            if ib[si] == tb[ti] {
                let r0 = ti;
                let s0 = inner_start + si;
                while ti < tb.len() && si < ib.len() && ib[si] == tb[ti] {
                    si += 1;
                    ti += 1;
                }
                runs.push((r0, ti, s0, inner_start + si));
            } else if tb[ti] == b' ' && matches!(ib[si], b'\n' | b'\r') {
                let s0 = inner_start + si;
                if ib[si] == b'\r' && ib.get(si + 1) == Some(&b'\n') {
                    si += 2;
                } else {
                    si += 1;
                }
                // Consume Markdown blockquote continuation prefixes (`> `) on wrapped inline code lines.
                loop {
                    let save = si;
                    while si < ib.len() && matches!(ib[si], b' ' | b'\t') {
                        si += 1;
                    }
                    if ib.get(si) == Some(&b'>') {
                        si += 1;
                        if ib.get(si) == Some(&b' ') {
                            si += 1;
                        }
                    } else {
                        si = save;
                        break;
                    }
                }
                runs.push((ti, ti + 1, s0, inner_start + si));
                ti += 1;
            } else {
                return None;
            }
        }
        let trailing = &ib[si..];
        if trailing.is_empty()
            || (si > 0 && matches!(trailing, [b' '] | [b'\n'] | [b'\r'] | [b'\r', b'\n']))
        {
            Some(runs)
        } else {
            None
        }
    };
    if let Some(runs) = try_from(0) {
        return Some(runs);
    }
    let ib = inner.as_bytes();
    let skip = if ib.starts_with(b"\r\n") {
        2
    } else if matches!(ib.first(), Some(b' ' | b'\n' | b'\r')) {
        1
    } else {
        return None;
    };
    try_from(skip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prose_search_bounds_matches_and_skips_link_destinations() {
        let repeated = "abc ".repeat(10_000);
        let terms = vec!["abc".into()];
        let query = crate::timeline::search::Query {
            terms: &terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert_eq!(prose_ranges(&repeated, query, 512).len(), 512);
        assert!(prose_has_match(&repeated, query));

        let link_only = "[Guide](https://example.test/ONLY_IN_URL) **Pro**of";
        let url_terms = vec!["ONLY_IN_URL".into()];
        let url_query = crate::timeline::search::Query {
            terms: &url_terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert!(!prose_has_match(link_only, url_query));

        let split_terms = vec!["Proof".into()];
        let split_query = crate::timeline::search::Query {
            terms: &split_terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert!(prose_has_match(link_only, split_query));

        let entity_terms = vec!["R&D".into()];
        let entity_query = crate::timeline::search::Query {
            terms: &entity_terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert!(prose_has_match("Team R&amp;D roadmap", entity_query));

        let dense_bold = "**hit** ".repeat(4_000);
        let bold_terms = vec!["hit".into()];
        let bold_query = crate::timeline::search::Query {
            terms: &bold_terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert_eq!(prose_ranges(&dense_bold, bold_query, 512).len(), 512);

        let many_blocks = "hit\n\n".repeat(2_000);
        let capped = prose_ranges(&many_blocks, bold_query, 512);
        assert!(!capped.is_empty() && capped.len() <= 16);

        let tight_list = "- foo\n  - bar\n";
        let merged_terms = vec!["foobar".into()];
        let merged_query = crate::timeline::search::Query {
            terms: &merged_terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert!(!prose_has_match(tight_list, merged_query));

        let code_nl = "`alpha\nbeta`";
        let alpha_terms = vec!["alpha".into()];
        let alpha_query = crate::timeline::search::Query {
            terms: &alpha_terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        let spans = prose_ranges(code_nl, alpha_query, 16);
        assert_eq!(spans, vec![vec![1..6]]);

        let hard_break = "alpha  \nbeta";
        let space_terms = vec!["alpha beta".into()];
        let space_query = crate::timeline::search::Query {
            terms: &space_terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert!(!prose_has_match(hard_break, space_query));
    }
}
