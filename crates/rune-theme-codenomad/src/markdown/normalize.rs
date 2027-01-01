use super::html_presentation;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag};
use std::borrow::Cow;

// Normalize only parsed events. Diagram fences stay on Kit's source path so the
// transcript can gate preview on completion and keep source actions on one frame.
pub(crate) fn literal_breaks(source: &str) -> Cow<'_, str> {
    literal_breaks_with_images(source, false, &|_, _| None)
}

pub(crate) fn file_markdown(source: &str) -> Cow<'_, str> {
    normalize_uncached(source, false, false, &|_, _| None)
}

pub(super) fn push_escaped_markdown(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '\n' => out.push_str("  \n"),
            '\r' => {}
            c if c.is_ascii_punctuation() => {
                use std::fmt::Write;
                let _ = write!(out, "&#{};", c as u32);
            }
            c => out.push(c),
        }
    }
}

/// Escapes inline text for Markdown without stripping characters, collapsing whitespace and
/// control characters to single spaces and stopping before `max_units` UTF-16 code units.
pub fn escape_inline(text: &str, max_units: usize) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(text.len().min(max_units));
    let mut units = 0usize;
    let mut pending_space = false;
    let mut entity = String::new();
    for c in text.chars() {
        if c.is_control() || c.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        let sep = usize::from(pending_space);
        if c.is_ascii_punctuation() {
            entity.clear();
            let _ = write!(entity, "&#{};", c as u32);
            let add = sep.saturating_add(entity.len());
            if units.saturating_add(add) > max_units {
                break;
            }
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push_str(&entity);
            units = units.saturating_add(add);
        } else {
            let add = sep.saturating_add(c.len_utf16());
            if units.saturating_add(add) > max_units {
                break;
            }
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(c);
            units = units.saturating_add(add);
        }
    }
    out
}

pub(super) fn push_escaped_image_fallback(out: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    // Empty-destination Markdown images stay inline plain text in Rune Kit and are skipped by its
    // URL autolinker, while keeping searchable text spans aligned for prose_ranges.
    out.push_str("![");
    for c in text.chars() {
        match c {
            '\n' => out.push(' '),
            '\r' => {}
            c if c.is_ascii_punctuation() => {
                use std::fmt::Write;
                let _ = write!(out, "&#{};", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push_str("]()");
}

pub(super) fn literal_breaks_with_images<'a>(
    source: &'a str,
    truncated: bool,
    fallback_label: &dyn Fn(&str, bool) -> Option<String>,
) -> Cow<'a, str> {
    super::stream_cache::normalize_prose_cached(
        source,
        truncated,
        fallback_label,
        normalize_uncached,
    )
}

#[cfg(test)]
pub(super) fn literal_breaks_with_images_uncached<'a>(
    source: &'a str,
    truncated: bool,
    fallback_label: &dyn Fn(&str, bool) -> Option<String>,
) -> Cow<'a, str> {
    normalize_uncached(source, truncated, true, fallback_label)
}

fn normalize_uncached<'a>(
    source: &'a str,
    truncated: bool,
    prose: bool,
    fallback_label: &dyn Fn(&str, bool) -> Option<String>,
) -> Cow<'a, str> {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let normalized = if prose {
        match crate::markdown_math::rewrite(source) {
            Cow::Borrowed(source) => html_presentation::rewrite(source, options, true),
            Cow::Owned(source) => {
                Cow::Owned(html_presentation::rewrite(&source, options, true).into_owned())
            }
        }
    } else {
        html_presentation::rewrite(source, options, false)
    };
    let source_ref: &str = &normalized;
    if !source_ref.contains(['<', '\n']) && !source_ref.contains("![") {
        return normalized;
    }
    let mut last = 0;
    let mut in_list_item = 0usize;
    let mut quote_depth = 0usize;
    let mut non_liftable_depth = 0usize;
    let mut kept_image_depth = 0usize;
    let mut stripped_image_depth = 0usize;
    let mut stripped_fallback = String::new();
    let mut stripped_alt = String::new();
    let mut result = String::new();
    let mut file_fence: Option<(std::ops::Range<usize>, String)> = None;
    for (event, range) in Parser::new_ext(source_ref, options).into_offset_iter() {
        if let Some((language, body)) = &mut file_fence {
            if let Event::Text(text) = &event {
                body.push_str(text);
            } else if matches!(event, Event::End(pulldown_cmark::TagEnd::CodeBlock)) {
                if crate::document_reader::mermaid_limit::over_limit(body) {
                    result.push_str(&source_ref[last..language.start]);
                    result.push_str("text");
                    last = language.end;
                }
                file_fence = None;
            }
            continue;
        }
        if stripped_image_depth > 0 {
            match event {
                Event::Start(Tag::Image { .. }) => stripped_image_depth += 1,
                Event::End(pulldown_cmark::TagEnd::Image) => {
                    stripped_image_depth -= 1;
                    if stripped_image_depth == 0 {
                        let shown =
                            if stripped_alt.trim().is_empty() && !stripped_fallback.is_empty() {
                                stripped_fallback.as_str()
                            } else {
                                stripped_alt.as_str()
                            };
                        push_escaped_image_fallback(&mut result, shown);
                        stripped_alt.clear();
                        stripped_fallback.clear();
                        last = range.end;
                    }
                }
                Event::Text(text)
                | Event::Code(text)
                | Event::InlineHtml(text)
                | Event::Html(text) => stripped_alt.push_str(&text),
                Event::SoftBreak | Event::HardBreak => stripped_alt.push(' '),
                _ => {}
            }
            continue;
        }
        match &event {
            Event::Start(Tag::Item) => {
                in_list_item += 1;
                continue;
            }
            Event::End(pulldown_cmark::TagEnd::Item) => {
                in_list_item = in_list_item.saturating_sub(1);
                continue;
            }
            Event::Start(Tag::BlockQuote(_)) => {
                quote_depth += 1;
                continue;
            }
            Event::End(pulldown_cmark::TagEnd::BlockQuote(_)) => {
                quote_depth = quote_depth.saturating_sub(1);
                continue;
            }
            Event::Start(
                Tag::Heading { .. }
                | Tag::TableCell
                | Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. },
            ) => {
                non_liftable_depth += 1;
                continue;
            }
            Event::End(
                pulldown_cmark::TagEnd::Heading(_)
                | pulldown_cmark::TagEnd::TableCell
                | pulldown_cmark::TagEnd::Emphasis
                | pulldown_cmark::TagEnd::Strong
                | pulldown_cmark::TagEnd::Strikethrough
                | pulldown_cmark::TagEnd::Link,
            ) => {
                non_liftable_depth = non_liftable_depth.saturating_sub(1);
                continue;
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                if kept_image_depth > 0 {
                    // Flatten every image nested inside a kept image's alt text (regardless of its
                    // destination) so discovery, search and rendering share the same lifted blocks.
                    result.push_str(&source_ref[last..range.start]);
                    stripped_image_depth = 1;
                    stripped_alt.clear();
                    stripped_fallback.clear();
                    continue;
                }
                if let Some(fallback) = fallback_label(dest_url, non_liftable_depth == 0) {
                    result.push_str(&source_ref[last..range.start]);
                    stripped_image_depth = 1;
                    stripped_alt.clear();
                    stripped_fallback = fallback;
                    continue;
                }
                kept_image_depth += 1;
                continue;
            }
            Event::End(pulldown_cmark::TagEnd::Image) => {
                kept_image_depth = kept_image_depth.saturating_sub(1);
                continue;
            }
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                if !prose {
                    let word = info.split(|c: char| c.is_whitespace() || c == ',').next();
                    if word.is_some_and(|word| {
                        word.eq_ignore_ascii_case("mermaid") || word.eq_ignore_ascii_case("mmd")
                    }) {
                        let header = source_ref[range.clone()].lines().next().unwrap_or_default();
                        let info = header
                            .trim_start()
                            .trim_start_matches(['`', '~'])
                            .trim_start();
                        let word = info.split_whitespace().next().unwrap_or_default();
                        let start = range.start + header.len() - info.len();
                        file_fence = Some((start..start + word.len(), String::new()));
                    }
                    continue;
                }
                let line_start = source_ref[..range.start].rfind('\n').map_or(0, |i| i + 1);
                let block = &source_ref[range.clone()];
                let truncated_end =
                    truncated && range.end == source_ref.len() && !block.ends_with('\n');
                if let Some((word, replacement)) = diagram_fence(
                    info,
                    &source_ref[line_start..range.start],
                    block,
                    in_list_item > 0,
                    quote_depth,
                    truncated_end,
                ) {
                    let start = range.start + word.start;
                    result.push_str(&source_ref[last..start]);
                    result.push_str(replacement);
                    last = range.start + word.end;
                    continue;
                }
            }
            _ => {}
        }
        match event {
            Event::SoftBreak if prose => {
                result.push_str(&source_ref[last..range.start]);
                result.push_str("  \n");
            }
            Event::Html(raw) | Event::InlineHtml(raw) => {
                result.push_str(&source_ref[last..range.start]);
                html_presentation::push_literal(&mut result, &raw);
            }
            _ => continue,
        }
        last = range.end;
    }
    if last == 0 {
        return normalized;
    }
    result.push_str(&source_ref[last..]);
    Cow::Owned(result)
}

fn diagram_fence(
    info: &str,
    line_prefix: &str,
    block: &str,
    in_list_item: bool,
    quote_depth: usize,
    truncated_end: bool,
) -> Option<(std::ops::Range<usize>, &'static str)> {
    let kit_word = info.split(|c: char| c.is_whitespace() || c == ',').next()?;
    if !(kit_word.eq_ignore_ascii_case("mermaid") || kit_word.eq_ignore_ascii_case("mmd")) {
        return None;
    }
    let line = block.lines().next()?;
    let opening = line.trim_start();
    let marker = opening.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let fence_len = opening.bytes().take_while(|&b| b == marker as u8).count();
    let language = opening[fence_len..].trim_start();
    let word = language.split_whitespace().next()?;
    let start = line.len() - language.len();
    // Kit recognizes comma modifiers; Solid only admits a whitespace-delimited language.
    // Route both forms through the ordinary code frame, retaining Copy even for plain source.
    let replacement = if word.eq_ignore_ascii_case("mermaid") || word.eq_ignore_ascii_case("mmd") {
        if !truncated_end
            && commonmark_closed(
                line_prefix,
                block,
                marker,
                fence_len,
                in_list_item,
                quote_depth,
            )
        {
            "mmd"
        } else {
            "mmd-open"
        }
    } else {
        "text"
    };
    Some((start..start + word.len(), replacement))
}

fn strip_container_prefix<'a>(
    line_prefix: &str,
    last: &'a str,
    in_list_item: bool,
    quote_depth: usize,
) -> Option<(&'a str, usize)> {
    if quote_depth == 0 {
        let indent = if in_list_item || line_prefix.bytes().any(|b| !matches!(b, b' ' | b'\t')) {
            line_prefix.chars().count()
        } else {
            0
        };
        return Some((last, indent));
    }
    let mut lp = line_prefix;
    let mut cur = last;
    for _ in 0..quote_depth {
        let pos = lp.find('>')?;
        let before = &lp[..pos];
        let before_limit = if before.bytes().any(|b| !matches!(b, b' ' | b'\t')) {
            before.chars().count() + 3
        } else {
            3
        };
        let trimmed = cur.trim_start_matches(' ');
        if cur.len() - trimmed.len() > before_limit {
            return None;
        }
        let rest = trimmed.strip_prefix('>')?;
        cur = rest.strip_prefix(' ').unwrap_or(rest);
        let after_lp = &lp[pos + 1..];
        lp = after_lp.strip_prefix(' ').unwrap_or(after_lp);
    }
    let after_indent = if in_list_item || lp.bytes().any(|b| !matches!(b, b' ' | b'\t')) {
        lp.chars().count()
    } else {
        0
    };
    Some((cur, after_indent))
}

fn commonmark_closed(
    line_prefix: &str,
    block: &str,
    marker: char,
    fence_len: usize,
    in_list_item: bool,
    quote_depth: usize,
) -> bool {
    let mut lines = block.lines();
    if lines.next().is_none() {
        return false;
    }
    let Some(last) = lines.last() else {
        return false;
    };
    let Some((tail, container_indent)) =
        strip_container_prefix(line_prefix, last, in_list_item, quote_depth)
    else {
        return false;
    };
    let indent = tail.bytes().take_while(|&b| b == b' ').count();
    if indent > container_indent + 3 {
        return false;
    }
    let rest = &tail[indent..];
    let closing = rest.bytes().take_while(|&b| b == marker as u8).count();
    closing >= fence_len && rest[closing..].bytes().all(|b| matches!(b, b' ' | b'\t'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{
        ImageSearch, LiftedImage, prose_has_highlight_with_images, prose_has_match,
        prose_has_match_with_images, prose_lifted_images,
        search::{prose_ranges, prose_ranges_with_images},
    };
    use rune_kit::markdown::{Block, parse};

    #[test]
    fn escape_inline_preserves_punctuation_and_bounds_without_splitting_entities() {
        let sample = "**/*.rs foo.*bar ls *.log apply_patch pkg/__init__.py `x`";
        let escaped = escape_inline(sample, 4096);
        assert_eq!(
            crate::markdown::plain_text(&escaped, false).trim_end(),
            sample
        );
        assert_eq!(escape_inline("  a\n\tb  ", 4096), "a b");
        let tight = escape_inline("a*b*c", 10);
        assert!(tight.encode_utf16().count() <= 10);
        assert_eq!(tight, "a&#42;b");
        assert_eq!(crate::markdown::plain_text(&tight, false).trim_end(), "a*b");
        assert_eq!(escape_inline("a*b", 4), "a");
    }

    #[test]
    fn literal_breaks_with_images_strips_only_selected_images_and_escapes_alt_text() {
        let source = "See ![*Chart* [1]](missing.png) and ![Ok](found.png) and ![](empty.png)\n\n## ![Head](found.png)\n\nOk again";
        let rewritten = literal_breaks_with_images(source, false, &|src, liftable| {
            if !liftable || src != "found.png" {
                Some(src.to_owned())
            } else {
                None
            }
        });
        assert_eq!(
            rewritten,
            "See ![Chart &#91;1&#93;]() and ![Ok](found.png) and ![empty&#46;png]()\n\n## ![Head]()\n\nOk again"
        );
        let terms = vec!["Chart".into()];
        let query = crate::timeline::search::Query {
            terms: &terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        let chart_spans = prose_ranges(&rewritten, query, 8);
        assert_eq!(chart_spans.len(), 1);
        assert_eq!(&rewritten[chart_spans[0][0].clone()], "Chart");
        let url_alt = literal_breaks_with_images(
            "![https://example.test/a.png](missing.png)",
            false,
            &|src, _| Some(src.to_owned()),
        );
        assert!(matches!(
            parse(&url_alt).as_slice(),
            [Block::Para(inline)] if inline.links.is_empty() && inline.text == "https://example.test/a.png"
        ));
        let ok_terms = vec!["Ok".into()];
        let ok_query = crate::timeline::search::Query {
            terms: &ok_terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        let (ok_spans, _, _) = prose_ranges_with_images(&rewritten, ok_query, 8, &|src| {
            if src == "found.png" {
                ImageSearch::Hidden { label: "Ok".into() }
            } else {
                ImageSearch::Inline
            }
        });
        assert_eq!(ok_spans.len(), 1);
        assert_eq!(&rewritten[ok_spans[0][0].clone()], "Ok");
        assert!(ok_spans[0][0].start > rewritten.find("## ![Head]()").unwrap());
        let remote_terms = vec!["Plan réseau".into()];
        let remote_query = crate::timeline::search::Query {
            terms: &remote_terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert!(prose_has_match(
            "# ![Plan réseau](https://example.test/plan.png)",
            remote_query
        ));
        assert!(prose_has_match(
            "![Plan réseau](https://example.test/plan.png)",
            remote_query
        ));
        let heading_remote = "# ![Plan réseau](https://example.test/plan.png)";
        let heading_spans = prose_ranges(heading_remote, remote_query, 8);
        assert_eq!(heading_spans.len(), 1);
        assert_eq!(&heading_remote[heading_spans[0][0].clone()], "Plan réseau");
        // A lifted remote image stays searchable but must not claim the active highlight span from
        // subsequent paintable prose.
        let lifted_then_prose = "![Plan réseau](https://example.test/plan.png)\n\nPlan réseau";
        let lifted_spans = prose_ranges(lifted_then_prose, remote_query, 8);
        assert_eq!(lifted_spans.len(), 1);
        assert_eq!(
            &lifted_then_prose[lifted_spans[0][0].clone()],
            "Plan réseau"
        );
        assert!(lifted_spans[0][0].start > lifted_then_prose.find("\n\n").unwrap());
        assert!(!prose_has_highlight_with_images(
            "![Plan réseau](https://example.test/plan.png)",
            false,
            remote_query,
            &|_, _| None,
            &|_| ImageSearch::Inline,
        ));
        // Rendered local image pixels keep their accessible label discoverable for hidden-input
        // visibility checks without claiming a highlight span (including empty-alt filename labels).
        assert!(prose_has_match_with_images(
            "![Plan réseau](local.png)",
            false,
            remote_query,
            &|_, _| None,
            &|_| ImageSearch::Hidden {
                label: "Plan réseau".into(),
            },
        ));
        assert!(!prose_has_highlight_with_images(
            "![Plan réseau](local.png)",
            false,
            remote_query,
            &|_, _| None,
            &|_| ImageSearch::Hidden {
                label: "Plan réseau".into(),
            },
        ));
        assert!(prose_has_match_with_images(
            "![](local.png)",
            false,
            remote_query,
            &|_, _| None,
            &|_| ImageSearch::Hidden {
                label: "Plan réseau".into(),
            },
        ));
        let html_alt = literal_breaks_with_images("![<chart>](missing.png)", false, &|src, _| {
            Some(src.to_owned())
        });
        assert_eq!(html_alt, "![&#60;chart&#62;]()");
        let html_terms = vec!["<chart>".into()];
        let html_query = crate::timeline::search::Query {
            terms: &html_terms,
            ranked: false,
            active: true,
            claimed: None,
        };
        assert!(prose_has_match(&html_alt, html_query));
        assert_eq!(
            prose_lifted_images(
                "![A](a.png)\n\n## ![B](b.png)\n\n*![C](c.png)*\n\n[![D](d.png)](https://example.test)\n\n> ![E](e.png)\n\n![outer ![inner](https://example.test/x.png) `code`](outer.png)\n\n![left![ ](https://example.test/i.png)right](ws.png)",
                false
            ),
            vec![
                LiftedImage {
                    src: "a.png".into(),
                    alt: "A".into(),
                },
                LiftedImage {
                    src: "e.png".into(),
                    alt: "E".into(),
                },
                LiftedImage {
                    src: "outer.png".into(),
                    alt: "outer inner code".into(),
                },
                LiftedImage {
                    src: "ws.png".into(),
                    alt: "left right".into(),
                },
            ]
        );
    }
}
