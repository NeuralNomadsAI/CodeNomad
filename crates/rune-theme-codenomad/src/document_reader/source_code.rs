use super::{editor, focus_scroll, viewport};
use crate::{Space, TextRole, layout::Layout, tokens};
use rune::{El, TextStyle};
use rune_kit::{code_editor, syntax};

#[derive(Clone, Copy)]
pub struct SearchHighlights<'a> {
    pub ranges: &'a [std::ops::Range<usize>],
    pub active: Option<usize>,
}

pub fn hold_source(
    key: &str,
    wrap: bool,
    version: impl std::hash::Hash,
    build: impl FnOnce() -> El,
) -> El {
    #[cfg(target_arch = "wasm32")]
    let version = (syntax::web_ready_generation(), version);
    rune::memo(
        // Memo sets the root key. Search and restoration must target the
        // scrollable child, not its overlay container.
        format!("{key}-scroll-area"),
        (
            crate::layout::appearance_key(),
            rune::text::font_epoch(),
            version,
        ),
        || {
            let view = build().key(key);
            let area = if wrap {
                view.hover_scrollbar()
            } else {
                view.hover_scrollbars_xy()
            };
            area.literal_direction()
        },
    )
}

pub(super) fn source_spans(
    dark: bool,
    path: &str,
    text: &str,
    highlights: Option<SearchHighlights<'_>>,
) -> Vec<rune::Span> {
    let t = tokens(dark);
    let syntax: Vec<(std::ops::Range<usize>, rune::Color)> = syntax::Highlighter::builtin()
        .highlight(syntax::lang_for_path(path), text)
        .iter()
        .filter_map(|(range, paint)| {
            use syntax::Syntax::*;
            let role = match paint {
                syntax::Paint::Kind(Comment | Punctuation) => "text-muted",
                syntax::Paint::Kind(Keyword | Type | Property) => "accent-primary",
                syntax::Paint::Kind(String) => "status-success",
                syntax::Paint::Kind(Number | Attribute) => "status-warning",
                _ => return None,
            };
            Some((range.clone(), t.color(role)))
        })
        .collect();
    layer_search_spans(dark, text.len(), &syntax, highlights)
}

pub(super) fn layer_search_spans(
    dark: bool,
    len: usize,
    syntax: &[(std::ops::Range<usize>, rune::Color)],
    highlights: Option<SearchHighlights<'_>>,
) -> Vec<rune::Span> {
    let Some(highlights) = highlights.filter(|h| !h.ranges.is_empty()) else {
        return syntax
            .iter()
            .map(|(range, color)| {
                let mut span = rune::Span::new(range.start, range.end);
                span.color = Some(*color);
                span
            })
            .collect();
    };
    let t = tokens(dark);
    let match_bg = t.color("transcript-search-mark");
    let active_bg = t.color("transcript-search-active");
    let active_ink = t.color("transcript-search-active-ink");
    let mut cuts: Vec<usize> = syntax
        .iter()
        .flat_map(|(r, _)| [r.start, r.end])
        .chain(highlights.ranges.iter().flat_map(|r| [r.start, r.end]))
        .filter(|&c| c <= len)
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<rune::Span> = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let syntax_color = syntax
            .get(syntax.partition_point(|(r, _)| r.end <= a))
            .filter(|(r, _)| r.start <= a)
            .map(|(_, c)| *c);
        let match_idx = highlights.ranges.partition_point(|r| r.end <= a);
        let matched = highlights
            .ranges
            .get(match_idx)
            .is_some_and(|r| r.start <= a);
        let is_active = matched && highlights.active == Some(match_idx);
        let bg = matched.then_some(if is_active { active_bg } else { match_bg });
        let color = if is_active {
            Some(active_ink)
        } else {
            syntax_color
        };
        if color.is_none() && bg.is_none() {
            continue;
        }
        match out.last_mut() {
            Some(last) if last.end as usize == a && last.color == color && last.bg == bg => {
                last.end = b as u32;
            }
            _ => {
                let mut span = rune::Span::new(a, b);
                span.color = color;
                span.bg = bg;
                out.push(span);
            }
        }
    }
    out
}

pub fn source(path: &str, text: &str, wrap: bool, view_width: Option<f32>) -> El {
    source_with_highlights(path, text, wrap, view_width, None)
}

const MIN_GUTTER_DIGITS: usize = 5;

pub(super) fn line_count(contents: &str) -> usize {
    contents.as_bytes().iter().filter(|&&c| c == b'\n').count() + 1
}

fn digit_count(n: usize) -> usize {
    if n < 10 { 1 } else { (n.ilog10() as usize) + 1 }
}

pub fn source_with_highlights(
    path: &str,
    text: &str,
    wrap: bool,
    view_width: Option<f32>,
    highlights: Option<SearchHighlights<'_>>,
) -> El {
    let dark = crate::layout::dark();
    let style = source_font_for(dark);
    let gap = tokens(dark).space(Space::Sm).px();
    let gutter_w = code_editor::gutter_width_for_digits(
        digit_count(line_count(text)).max(MIN_GUTTER_DIGITS),
        style,
    );
    let wrap_width = wrap
        .then_some(view_width)
        .flatten()
        .filter(|view| view.is_finite())
        .map(|view| (view - gutter_w - gap).max(1.0));
    let gutter = code_editor::LineNumberGutter::new(text)
        .style(style)
        .width(gutter_w)
        .wrap_width(wrap_width)
        .wrap_anywhere(wrap)
        .build(&editor::code_kit(dark))
        .mr(gap);
    let source = rune::rich(text, source_spans(dark, path, text, highlights))
        .key("file-source-text")
        .selectable(true)
        .literal_direction()
        .font(style);
    let source = if wrap {
        source.grow(1.0).min_w(0.0).wrap_anywhere()
    } else {
        source
    };
    rune::row()
        .w_full()
        .literal_direction()
        .child(gutter)
        .child(source)
}

pub fn source_view(content: El, wrap: bool) -> El {
    source_view_for(crate::layout::dark(), content, wrap)
}

pub(super) fn source_view_for(dark: bool, content: El, wrap: bool) -> El {
    let t = tokens(dark);
    focus_scroll(dark, viewport(content, wrap))
        .key("file-source-scroll")
        .literal_direction()
        .fill(t.color("surface-inset"))
        .px(t.space(Space::Sm).px())
}

pub fn source_font() -> TextStyle {
    source_font_for(crate::layout::dark())
}

pub(super) fn source_font_for(dark: bool) -> TextStyle {
    let t = tokens(dark);
    // Monaco uses 13px and the default 1.5 line height, rounded down.
    let mut style = t.text(TextRole::Mono);
    style.size = 13.0;
    style.line_height = 19.0;
    style
}

pub(super) fn gutter_width(style: TextStyle, lines: usize) -> f32 {
    rune::text::advance("00000", style).max(rune::text::advance(&lines.to_string(), style))
}

pub(super) fn wrapped_rows(line: &str, style: TextStyle, width: Option<f32>) -> usize {
    if line.is_empty()
        || (width.is_none() && !line.contains(['\u{b}', '\u{c}', '\u{85}', '\u{2028}', '\u{2029}']))
    {
        return 1;
    }
    let options = rune::text::RichLayoutOptions::new()
        .direction(rune::Direction::Ltr)
        .wrap_anywhere();
    let (_, height) =
        rune::text::measure_with(line.trim_end_matches('\r'), &[], style, width, options);
    ((height / style.line_px()).round() as usize).max(1)
}

pub(super) fn gutter_palette_key(dark: bool) -> (bool, Option<crate::palettes::PaletteKey>) {
    (
        dark,
        crate::palettes::effective(dark).map(|palette| palette.cache_key()),
    )
}

pub(super) fn gutter_style(
    dark: bool,
    contents: &str,
    view_width: Option<f32>,
    style: TextStyle,
    body_inset: f32,
) -> El {
    use std::fmt::Write;
    let lines = line_count(contents);
    let t = tokens(dark);
    let width = gutter_width(style, lines);
    let gap = t.space(Space::Lg).px() - body_inset;
    let wrap = view_width.map(|view| (view - width - gap - 2.0 * body_inset).max(1.0));
    rune::memo(
        "file-line-numbers",
        (
            gutter_palette_key(dark),
            wrap.map(f32::to_bits),
            style.line_px().to_bits(),
            gap.to_bits(),
            contents,
        ),
        || {
            let mut numbers = String::new();
            for (i, line) in contents.split('\n').enumerate() {
                if i != 0 {
                    numbers.push('\n');
                }
                let _ = write!(numbers, "{}", i + 1);
                if i + 1 < lines {
                    numbers.extend(std::iter::repeat_n(
                        '\n',
                        wrapped_rows(line, style, wrap) - 1,
                    ));
                }
            }
            rune::text(numbers)
                .a11y_hidden()
                .font(style)
                .w(width)
                .pr(t.space(Space::Sm).px())
                .mr(gap)
                .align(rune::Align::End)
                .color(t.color("text-muted"))
        },
    )
}

pub fn source_width(view: f32) -> f32 {
    source_width_for(crate::layout::dark(), view)
}

pub(super) fn source_width_for(dark: bool, view: f32) -> f32 {
    view - 2.0 * tokens(dark).space(Space::Sm).px()
}
