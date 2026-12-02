use crate::{Space, TextRole, kit, layout::dark, tokens};
use pulldown_cmark::{CodeBlockKind, Event, LinkType, Options, Parser, Tag};
use rune::{El, ScrollSpec, rich};
pub use rune_kit::markdown::ImageFrame;
use rune_kit::markdown::{Block, parse};
use rune_kit::{CodeFrame, DiffFrame, Markdown, MarkdownStyle, syntax};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

mod html_presentation;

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

pub fn prose_has_match(source: &str, query: crate::timeline::search::Query<'_>) -> bool {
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
        blocks: Vec<Block>,
        alts: &mut std::collections::HashMap<String, std::collections::VecDeque<String>>,
        found: &mut Vec<LiftedImage>,
    ) {
        for block in blocks {
            match block {
                Block::Image { src, alt, .. } => {
                    let normalized_alt = alts
                        .get_mut(&src)
                        .and_then(std::collections::VecDeque::pop_front)
                        .unwrap_or(alt);
                    found.push(LiftedImage {
                        src,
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
    collect(parse(&normalized), &mut alts, &mut found);
    found
}

pub fn prose_image(image: El) -> El {
    image.radius(0.0).cursor(rune::Cursor::Default)
}

pub fn prose_image_placeholder([width, height]: [u32; 2], max_h: f32, label: &str) -> El {
    let ratio = if width > 0 && height > 0 {
        width as f32 / height as f32
    } else {
        1.0
    };
    rune::el()
        .aspect_fit(ratio)
        .max_w(width.max(1) as f32)
        .max_h(if max_h > 0.0 { max_h } else { 512.0 })
        .radius(0.0)
        .role("img")
        .label(label)
}

pub fn prose_fallback_text(label: &str, query: Option<crate::timeline::search::Query<'_>>) -> El {
    crate::timeline::search::ink(rune::text(label.to_owned()).selectable(true), label, query)
}

pub fn blank_pixel(wake: rune::Waker) -> rune::Image {
    rune::ImageCache::new(wake).rgba(1, 1, [0_u8, 0, 0, 0])
}

#[allow(clippy::too_many_arguments)]
pub fn prose<S: 'static>(
    source: &str,
    streaming: bool,
    truncated: bool,
    highlight: bool,
    query: Option<crate::timeline::search::Query<'_>>,
    link: impl Fn(&mut S, &str, &mut rune::Tx) + 'static,
    secondary: impl Fn(&mut S, &str, (f32, f32), &mut rune::Tx) + 'static,
    help: impl Fn(&str) -> Option<String> + 'static,
    wrapped: impl Fn(usize, &str) -> bool + 'static,
    frame: impl Fn(El, &CodeFrame<'_>) -> El + 'static,
    diff_frame: impl Fn(El, &DiffFrame<'_>) -> El + 'static,
) -> El {
    prose_with_images(
        source,
        streaming,
        truncated,
        highlight,
        query,
        link,
        secondary,
        help,
        wrapped,
        frame,
        diff_frame,
        &|_, _| None,
        &|_| ImageSearch::Inline,
        |_| None,
        |el, _, _| prose_image(el),
    )
}

#[inline(never)]
pub(crate) fn codenomad_markdown_style(
    kit: &rune_kit::Kit,
    dark: bool,
    code_block_border: rune::Color,
    highlight: bool,
) -> Box<MarkdownStyle> {
    let style = codenomad_markdown_headings(kit, dark);
    let style = codenomad_markdown_margins(style);
    let style = codenomad_markdown_code(style, dark, code_block_border);
    let style = codenomad_markdown_blocks(style, dark);
    codenomad_markdown_links(style, kit, dark, highlight)
}

pub(crate) fn codenomad_syntax_theme(kit: &rune_kit::Kit, dark: bool) -> syntax::SyntaxTheme {
    let t = tokens(dark);
    // BA61: match Solid's github-dark / github-light-high-contrast string ink (off-white in dark,
    // high-contrast dark ink in light) instead of rune-kit's green default.
    syntax::SyntaxTheme::from_kit(kit).with(syntax::Syntax::String, t.color("text-primary"))
}

/// BA59: align prose body optical measure with Solid's Chromium 13px Segoe UI (~2.6% wider
/// than Parley's unhinted 13.0px advance: 540px vs 526px on identical prose).
fn prose_body_size(base_size: f32) -> f32 {
    (base_size * 1.027).min(13.4)
}

pub(crate) fn heading_font_for_level(dark: bool, level: u8) -> rune::TextStyle {
    let t = tokens(dark);
    let base = t.number("font-size-base").px();
    let weight = t.number("font-weight-semibold").px();
    let size = match level {
        1 => t.metric("readerHeading1", "fontSize").px(),
        2 => t.metric("readerHeading2", "fontSize").px(),
        3 => t.metric("readerHeading3", "fontSize").px(),
        4 => t.metric("readerHeading4", "fontSize").px(),
        5 => base + 1.0,
        _ => base + 0.5,
    };
    let lh = match level {
        1 => t.metric("readerHeading1", "lineHeight").px(),
        2 => t.metric("readerHeading2", "lineHeight").px(),
        3 => t.metric("readerHeading3", "lineHeight").px(),
        4 => t.metric("readerHeading4", "lineHeight").px(),
        _ => size * 1.3,
    };
    rune::TextStyle::new(size, weight).lh(lh)
}

pub(crate) fn heading_margin_for_level(dark: bool, level: u8) -> [f32; 2] {
    let size = heading_font_for_level(dark, level).size;
    [size * 0.9, size * 0.55]
}

#[inline(never)]
fn codenomad_markdown_headings(kit: &rune_kit::Kit, dark: bool) -> Box<MarkdownStyle> {
    let t = tokens(dark);
    let base = t.text(TextRole::Body);
    let body_size = prose_body_size(base.size);
    let body_font = rune::TextStyle::new(body_size, base.weight)
        .lh((body_size * t.number("line-height-normal").px()).round());
    // Apply levels 1..=4 in ascending order because rune-kit's level 3 also populates level 4+.
    Box::new(
        MarkdownStyle::from_kit(kit)
            .body_font(body_font)
            .heading_font(1, heading_font_for_level(dark, 1))
            .heading_font(2, heading_font_for_level(dark, 2))
            .heading_font(3, heading_font_for_level(dark, 3))
            .heading_font(4, heading_font_for_level(dark, 4))
            .heading_color(t.color("text-primary")),
    )
}

#[inline(never)]
fn codenomad_markdown_margins(style: Box<MarkdownStyle>) -> Box<MarkdownStyle> {
    Box::new(
        (*style)
            .heading_margin(1, 14.4, 8.8)
            .heading_margin(2, 13.95, 8.53)
            .heading_margin(3, 13.5, 8.25)
            .heading_margin(4, 13.05, 7.98)
            .paragraph_margin(0.0, 16.0)
            .code_margin(10.0, 10.0)
            .table_margin(16.0, 16.0),
    )
}

#[inline(never)]
fn codenomad_markdown_code(
    style: Box<MarkdownStyle>,
    dark: bool,
    code_block_border: rune::Color,
) -> Box<MarkdownStyle> {
    let t = tokens(dark);
    let body_size = prose_body_size(t.number("font-size-base").px());
    let code_size = t.number("font-size-sm").px();
    // BA61: 19px code block line-height matching Solid.
    let code_block_font = rune::TextStyle::new(code_size, t.number("font-weight-regular").px())
        .lh(19.0)
        .mono();
    // Solid's inline <code> uses surface-muted. Keep the Rune padding span
    // smaller than the body font so it doesn't shift the list marker baseline.
    Box::new(
        (*style)
            .code_block(t.color("surface-inset"), code_block_border)
            .code_block_padding(12.0, 12.0)
            .code_block_radius(0.0)
            .code_block_font(code_block_font)
            .code_block_text(t.color("text-primary"))
            .plain_code_text(t.color("text-primary"))
            .inline_code_bg(t.color("surface-muted"))
            .inline_code_text(t.color("text-primary"))
            .inline_code_pad(2.5)
            .inline_code_font(code_size / body_size, t.number("font-weight-regular").px()),
    )
}

#[inline(never)]
fn codenomad_markdown_blocks(style: Box<MarkdownStyle>, dark: bool) -> Box<MarkdownStyle> {
    let t = tokens(dark);
    // BA56: outside list markers in primary ink (~36px indent, 4px gap) so ordered `1.` aligns
    // right beside the text in white body font and unordered/nested bullets render as solid discs.
    Box::new(
        (*style)
            .muted(t.color("text-primary"))
            .list(36.0, 4.0)
            .list_markers_outside(true)
            .list_margin(8.0, 8.0)
            .quote(t.color("border-base"), 3.0, 16.0, t.color("text-secondary"))
            .quote_margin(0.0, 16.0)
            .rule(t.color("border-base"))
            .rule_margin(14.4, 14.4),
    )
}

#[inline(never)]
fn codenomad_markdown_links(
    style: Box<MarkdownStyle>,
    kit: &rune_kit::Kit,
    dark: bool,
    highlight: bool,
) -> Box<MarkdownStyle> {
    let t = tokens(dark);
    // Rune's table rules are half-point hairlines; a stronger divider keeps the
    // grid legible against the canvas in both appearances.
    let table_rule = t.color("border-divider");
    let table_fill = if dark {
        t.color("markdown-table-row-odd")
    } else {
        t.color("surface-canvas")
    };
    Box::new(
        (*style)
            .strong_weight(t.number("font-weight-regular").px())
            .strong_color(t.color("message-assistant-border"))
            .link(t.color("accent-primary"))
            .link_hover(t.color("accent-hover"))
            .link_underline(rune::Color::TRANSPARENT)
            .task_checkbox(
                14.0,
                0.0,
                8.0,
                None,
                t.color("accent-primary"),
                t.color("text-inverted"),
                t.color("surface-field"),
                t.color("border-strong"),
            )
            .table_column_align(true)
            .table_frame(table_fill, t.color("border-base"), 0.5)
            .table_rules(table_rule)
            .table_column_rules(Some(table_rule))
            .table_header_fill(t.color("surface-secondary"))
            .table_header_rule(table_rule)
            .table_header_text(t.color("text-primary"))
            .table_header_weight(t.number("font-weight-semibold").px())
            .table_font(t.text(TextRole::Body))
            .table_cell_padding(t.space(Space::Md).px(), t.space(Space::Sm).px())
            .table_header_pad(t.space(Space::Md).px(), t.space(Space::Sm).px())
            .table_full_width(false)
            .table_tabular_figures(true)
            .syntax_highlight(highlight)
            .syntax_theme(codenomad_syntax_theme(kit, dark))
            .diagram_max_items(crate::document_reader::MERMAID_MAX_ITEMS),
    )
}

pub(crate) fn blockquote_frame(
    dark: bool,
) -> impl Fn(El, &rune_kit::markdown::QuoteFrame<'_>) -> El + 'static {
    let fill = tokens(dark).color("surface-muted");
    move |el, _| el.fill(fill).py(8.0)
}

#[inline(never)]
pub(crate) fn prose_style(kit: &rune_kit::Kit, dark: bool, highlight: bool) -> Box<MarkdownStyle> {
    let style = codenomad_markdown_style(kit, dark, rune::Color::TRANSPARENT, highlight);
    // BA55: thread messages match Solid's `* { margin: 0 }` on `<p>` so consecutive paragraphs in
    // one message advance by one line (~20 px) without a blank gap, leaving `codenomad_markdown_style`
    // (BA63 Markdown file preview) untouched.
    // BA56: thread lists match Solid `.markdown-body ul, .markdown-body ol` (`padding-inline-start: 1.5rem`
    // = 24 px per level, ~23 px level 1 / ~46 px level 2), leaving `codenomad_markdown_style` (BA63) untouched.
    // BA94: rune-kit's `table_frame` and `table_outline(Some(_))` hardcode `radius(6.0)`; clearing
    // the rounded outline via `table_outline(None)` keeps thread Markdown tables square (`0.0`)
    // with header fill and horizontal/vertical grid rules (upgrade to explicit `table_radius(0.0)`
    // if rune-kit adds one), leaving `codenomad_markdown_style` (BA63) untouched.
    let style = Box::new(
        (*style)
            .paragraph_margin(0.0, 0.0)
            .list(24.0, 4.0)
            .table_outline(None),
    );
    match PROSE_ACCENT.with(std::cell::Cell::get) {
        ProseAccent::Assistant => style,
        ProseAccent::User => {
            let user = tokens(dark).color("message-user-border");
            Box::new((*style).strong_color(user).heading_color(user))
        }
    }
}

type ProseHighlights = (
    Vec<(Vec<std::ops::Range<usize>>, rune_kit::markdown::Highlight)>,
    Option<String>,
);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProseAccent {
    #[default]
    Assistant,
    User,
}

thread_local! {
    static PROSE_ACCENT: std::cell::Cell<ProseAccent> =
        const { std::cell::Cell::new(ProseAccent::Assistant) };
    static CODE_BLOCK_OFFSET: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static DIFF_BLOCK_OFFSET: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Returns the document-wide code block index when rendering split Markdown heading segments.
pub fn code_block_index(frame_index: usize) -> usize {
    frame_index + CODE_BLOCK_OFFSET.with(std::cell::Cell::get)
}

/// Returns the document-wide diff block index when rendering split Markdown heading segments.
pub fn diff_block_index(frame_index: usize) -> usize {
    frame_index + DIFF_BLOCK_OFFSET.with(std::cell::Cell::get)
}

fn with_block_offsets<T>(code_offset: usize, diff_offset: usize, f: impl FnOnce() -> T) -> T {
    CODE_BLOCK_OFFSET.with(|code_slot| {
        DIFF_BLOCK_OFFSET.with(|diff_slot| {
            let prev_code = code_slot.replace(code_offset);
            let prev_diff = diff_slot.replace(diff_offset);
            struct Reset<'a>(
                &'a std::cell::Cell<usize>,
                usize,
                &'a std::cell::Cell<usize>,
                usize,
            );
            impl Drop for Reset<'_> {
                fn drop(&mut self) {
                    self.0.set(self.1);
                    self.2.set(self.3);
                }
            }
            let _guard = Reset(code_slot, prev_code, diff_slot, prev_diff);
            f()
        })
    })
}

/// Scope the `--markdown-accent` and `--markdown-heading-color` tokens used for Markdown
/// `**strong**` spans and headings during prose construction.
pub fn with_prose_accent<T>(accent: ProseAccent, f: impl FnOnce() -> T) -> T {
    PROSE_ACCENT.with(|slot| {
        let prev = slot.replace(accent);
        struct Reset<'a>(&'a std::cell::Cell<ProseAccent>, ProseAccent);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.set(self.1);
            }
        }
        let _guard = Reset(slot, prev);
        f()
    })
}

#[inline(never)]
fn prose_highlights(
    source: &str,
    dark: bool,
    query: Option<crate::timeline::search::Query<'_>>,
    image_search_text: &dyn Fn(&str) -> ImageSearch,
) -> ProseHighlights {
    let Some(q) = query else {
        return (Vec::new(), None);
    };
    let t = tokens(dark);
    let mut matches = Vec::new();
    let (ranges, first_image, _) = prose_ranges_with_images(source, q, 512, image_search_text);
    let active_image = if q.active
        && first_image.is_some()
        && q.claimed.is_none_or(|claimed| !claimed.replace(true))
    {
        first_image
    } else {
        None
    };
    matches.extend(ranges.into_iter().enumerate().map(|(i, spans)| {
        let hl = if active_image.is_none()
            && q.active
            && i == 0
            && q.claimed.is_none_or(|claimed| !claimed.replace(true))
        {
            rune_kit::markdown::Highlight::current()
                .bg(t.color("transcript-search-active"))
                .fg(t.color("transcript-search-active-ink"))
                .radius(0.0)
                .key("history-search-match")
        } else {
            rune_kit::markdown::Highlight::new()
                .bg(t.color("transcript-search-mark"))
                .radius(0.0)
        };
        (spans, hl)
    }));
    (matches, active_image)
}

#[inline(never)]
fn prose_markdown_base(
    source: String,
    style: Box<MarkdownStyle>,
    matches: Vec<(Vec<std::ops::Range<usize>>, rune_kit::markdown::Highlight)>,
    streaming: bool,
) -> Box<Markdown> {
    let md = Box::new(Markdown::new(source).style(*style).highlights(matches));
    prose_markdown_flags(md, streaming)
}

#[inline(never)]
fn prose_markdown_flags(md: Box<Markdown>, streaming: bool) -> Box<Markdown> {
    Box::new(
        (*md)
            .selectable(true)
            .tasks_read_only()
            .scroll_wide(true)
            .streaming(streaming),
    )
}

#[inline(never)]
fn prose_markdown_links<S: 'static>(
    md: Box<Markdown>,
    link: impl Fn(&mut S, &str, &mut rune::Tx) + 'static,
    secondary: impl Fn(&mut S, &str, (f32, f32), &mut rune::Tx) + 'static,
    help: impl Fn(&str) -> Option<String> + 'static,
) -> Box<Markdown> {
    Box::new(
        (*md)
            .on_link_tx(link)
            .on_link_secondary(move |s, href, press, tx| secondary(s, href, (press.x, press.y), tx))
            .link_help(help),
    )
}

#[inline(never)]
fn prose_markdown_media(
    md: Box<Markdown>,
    image: impl Fn(&str) -> Option<rune::Image> + 'static,
    image_frame: impl Fn(El, &ImageFrame<'_>, Option<&str>) -> El + 'static,
    active_image_key: Option<String>,
) -> Box<Markdown> {
    Box::new(
        (*md)
            .images(image)
            .image_frame(move |el, frame| image_frame(el, frame, active_image_key.as_deref())),
    )
}

#[inline(never)]
fn prose_markdown_frames(
    md: Box<Markdown>,
    dark: bool,
    wrapped: impl Fn(usize, &str) -> bool + 'static,
    frame: impl Fn(El, &CodeFrame<'_>) -> El + 'static,
    diff_frame: impl Fn(El, &DiffFrame<'_>) -> El + 'static,
    kit: &rune_kit::Kit,
) -> El {
    (*md)
        .code_wrap(wrapped)
        .code_frame(frame)
        .diff_frame(diff_frame)
        .quote_frame(blockquote_frame(dark))
        .build(kit)
}

struct HeadingSegment {
    range: std::ops::Range<usize>,
    deep_level: Option<u8>,
    top_margin: f32,
    bottom_margin: f32,
    code_offset: usize,
    diff_offset: usize,
}

impl HeadingSegment {
    fn render_source(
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
struct SegmentReferences<'a> {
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
fn split_deep_headings(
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
                    &parse(&source[range.clone()]),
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
            count_rendered_blocks(&parse(slice), &mut code_offset, &mut diff_offset);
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

fn slice_matches(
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

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_document_markdown<S: 'static>(
    dark: bool,
    source: &str,
    style: MarkdownStyle,
    diagram_label: &'static str,
    open: std::rc::Rc<impl Fn(&mut S, &str, &mut rune::Tx) + 'static>,
    wrap: std::rc::Rc<impl Fn(usize, &str) -> bool + 'static>,
    code_header: std::rc::Rc<impl Fn(&CodeFrame<'_>) -> El + 'static>,
    image: std::rc::Rc<impl Fn(&str) -> Option<rune::Image> + 'static>,
) -> El {
    let kit = &*kit(dark);
    let build_one = |seg_source: String, seg_style: MarkdownStyle, code_offset: usize| {
        let (open, wrap, code_header, image) = (
            open.clone(),
            wrap.clone(),
            code_header.clone(),
            image.clone(),
        );
        with_block_offsets(code_offset, 0, || {
            Markdown::new(seg_source)
                .style(seg_style)
                .tasks_read_only()
                .selectable(true)
                .scroll_wide(true)
                .code_wrap(move |index, src| wrap(index + code_offset, src))
                .code_frame(move |body, code| {
                    rune::col().w_full().child(code_header(code)).child(body)
                })
                .quote_frame(blockquote_frame(dark))
                .on_link_tx(move |state, href, tx| open(state, href, tx))
                .images(move |src| image(src))
                .diagram_frame(move |diagram, _| diagram.label(diagram_label))
                .build(kit)
        })
    };
    let Some((segments, ref_defs)) = split_deep_headings(source, dark, 16.0) else {
        return build_one(source.to_owned(), style, 0);
    };
    let mut container = rune::col().w_full().selection_group(true);
    let mut prev_bottom = 0.0f32;
    for (idx, seg) in segments.into_iter().enumerate() {
        let (slice, _, seg_style) = seg.render_source(source, &ref_defs, &style, dark);
        let mut el = build_one(slice, seg_style, seg.code_offset)
            .selection_group(false)
            .key(format!("md-seg-{idx}"));
        if idx > 0 {
            let gap = prev_bottom.max(seg.top_margin);
            if gap > 0.0 {
                el = el.mt(gap);
            }
        }
        prev_bottom = seg.bottom_margin;
        container = container.child(el);
    }
    container
}

#[allow(clippy::too_many_arguments)]
pub fn prose_with_images<S: 'static>(
    source: &str,
    streaming: bool,
    truncated: bool,
    highlight: bool,
    query: Option<crate::timeline::search::Query<'_>>,
    link: impl Fn(&mut S, &str, &mut rune::Tx) + 'static,
    secondary: impl Fn(&mut S, &str, (f32, f32), &mut rune::Tx) + 'static,
    help: impl Fn(&str) -> Option<String> + 'static,
    wrapped: impl Fn(usize, &str) -> bool + 'static,
    frame: impl Fn(El, &CodeFrame<'_>) -> El + 'static,
    diff_frame: impl Fn(El, &DiffFrame<'_>) -> El + 'static,
    fallback_label: &dyn Fn(&str, bool) -> Option<String>,
    image_search_text: &dyn Fn(&str) -> ImageSearch,
    image: impl Fn(&str) -> Option<rune::Image> + 'static,
    image_frame: impl Fn(El, &ImageFrame<'_>, Option<&str>) -> El + 'static,
) -> El {
    let dark = dark();
    let kit = &*kit(dark);
    let style = prose_style(kit, dark, highlight);
    let source = literal_breaks_with_images(source, truncated, fallback_label).into_owned();
    let (matches, active_image_key) = prose_highlights(&source, dark, query, image_search_text);
    let Some((segments, ref_defs)) = split_deep_headings(&source, dark, 0.0) else {
        let md = prose_markdown_base(source, style, matches, streaming);
        let md = prose_markdown_links(md, link, secondary, help);
        let md = prose_markdown_media(md, image, image_frame, active_image_key);
        return prose_markdown_frames(md, dark, wrapped, frame, diff_frame, kit);
    };
    let link = std::rc::Rc::new(link);
    let secondary = std::rc::Rc::new(secondary);
    let help = std::rc::Rc::new(help);
    let wrapped = std::rc::Rc::new(wrapped);
    let frame = std::rc::Rc::new(frame);
    let diff_frame = std::rc::Rc::new(diff_frame);
    let image = std::rc::Rc::new(image);
    let image_frame = std::rc::Rc::new(image_frame);
    let last_idx = segments.len().saturating_sub(1);
    let mut container = rune::col().w_full().selection_group(true);
    let mut prev_bottom = 0.0f32;
    for (idx, seg) in segments.into_iter().enumerate() {
        let (slice, prefix_len, seg_style) = seg.render_source(&source, &ref_defs, &style, dark);
        let seg_matches = slice_matches(&matches, &seg.range, prefix_len);
        let seg_style = Box::new(seg_style);
        let (link, secondary, help, wrapped, frame, diff_frame, image, image_frame) = (
            link.clone(),
            secondary.clone(),
            help.clone(),
            wrapped.clone(),
            frame.clone(),
            diff_frame.clone(),
            image.clone(),
            image_frame.clone(),
        );
        let code_offset = seg.code_offset;
        let diff_offset = seg.diff_offset;
        let seg_streaming = streaming && idx == last_idx;
        let mut el = with_block_offsets(code_offset, diff_offset, || {
            let md = prose_markdown_base(slice, seg_style, seg_matches, seg_streaming);
            let md = prose_markdown_links(
                md,
                move |s, href, tx| link(s, href, tx),
                move |s, href, pt, tx| secondary(s, href, pt, tx),
                move |href| help(href),
            );
            let md = prose_markdown_media(
                md,
                move |src| image(src),
                move |el, img, active| image_frame(el, img, active),
                active_image_key.clone(),
            );
            prose_markdown_frames(
                md,
                dark,
                move |i, lang| wrapped(i + code_offset, lang),
                move |el, code| frame(el, code),
                move |el, diff| diff_frame(el, diff),
                kit,
            )
        })
        .selection_group(false)
        .key(format!("md-seg-{idx}"));
        if idx > 0 {
            let gap = prev_bottom.max(seg.top_margin);
            if gap > 0.0 {
                el = el.mt(gap);
            }
        }
        prev_bottom = seg.bottom_margin;
        container = container.child(el);
    }
    container
}

#[cfg(test)]
fn prose_ranges(
    source: &str,
    query: crate::timeline::search::Query<'_>,
    limit: usize,
) -> Vec<Vec<std::ops::Range<usize>>> {
    prose_ranges_with_images(source, query, limit, &|_| ImageSearch::Inline).0
}

fn prose_ranges_with_images(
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

pub fn link_menu<S: 'static>(
    tx: &mut rune::Tx,
    point: (f32, f32),
    open: &str,
    copy: &str,
    help: Option<String>,
    look: crate::layout::PopupMenuLook,
    pick: impl FnOnce(&mut S, Option<&str>, &mut rune::Tx) + 'static,
) {
    use rune::{PopupItem, PopupMenu};
    let mut menu = PopupMenu::new().style(look.into_style());
    if let Some(help) = help {
        menu = menu.item(PopupItem::new("link-help", help).enabled(false));
    }
    tx.popup_menu(
        menu.item(PopupItem::new("open", open))
            .item(PopupItem::new("copy-link", copy)),
        point,
        pick,
    );
}

// Normalize only parsed events. Diagram fences stay on Kit's source path so the
// transcript can gate preview on completion and keep source actions on one frame.
pub(crate) fn literal_breaks(source: &str) -> Cow<'_, str> {
    literal_breaks_with_images(source, false, &|_, _| None)
}

pub(crate) fn file_markdown(source: &str) -> Cow<'_, str> {
    normalize(source, false, false, &|_, _| None)
}

fn push_escaped_markdown(out: &mut String, text: &str) {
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

fn push_escaped_image_fallback(out: &mut String, text: &str) {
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

fn literal_breaks_with_images<'a>(
    source: &'a str,
    truncated: bool,
    fallback_label: &dyn Fn(&str, bool) -> Option<String>,
) -> Cow<'a, str> {
    normalize(source, truncated, true, fallback_label)
}

fn normalize<'a>(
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

pub fn language_for_path(path: &str) -> &str {
    syntax::lang_for_path(path).unwrap_or("text")
}

pub fn copy_button<S: 'static>(label: &str, copy: impl Fn(&mut S, &mut rune::Tx) + 'static) -> El {
    crate::transcript::copy_action(label, copy)
}

pub fn hold_frame(key: String, stamp: impl std::hash::Hash, build: impl FnOnce() -> El) -> El {
    rune::memo(key, (crate::layout::appearance_key(), stamp), build)
}

pub const STEP_DETACH_THRESHOLD: f32 = 24.0;

pub fn tool_pane(content: El, large: bool) -> El {
    follow_tool_pane(content, large, false)
}

pub fn follow_tool_pane(content: El, large: bool, stick_bottom: bool) -> El {
    rune::col()
        .w_full()
        .max_h(tool_lines(if large { 30 } else { 15 }))
        .scroll(ScrollSpec { stick_bottom })
        .child(content)
}

#[allow(clippy::too_many_arguments)]
pub fn steps_pane<S: 'static>(
    key: String,
    label: &str,
    count: usize,
    version: u64,
    row_key: impl for<'a> Fn(&'a S, usize) -> std::borrow::Cow<'a, str> + 'static,
    build: impl Fn(&S, usize) -> El + 'static,
    on_visible: impl Fn(&mut S, std::ops::Range<usize>) -> bool + 'static,
    on_at_bottom: impl Fn(&mut S, bool) -> bool + 'static,
    on_selection: impl Fn(&mut S, &rune::SelectionChange, &mut rune::Tx) + 'static,
) -> El {
    let gap = tokens(dark()).space(Space::Sm).px();
    let list = crate::layout::transcript_rows(count, row_key, build)
        .key(format!("{key}-list"))
        .role("list")
        .label(label)
        .gap(gap)
        .virtual_rows_version(version)
        .on_visible_rows(on_visible);
    rune::col()
        .key(key)
        .w_full()
        .max_h(tool_lines(30))
        .scroll(ScrollSpec { stick_bottom: true })
        .scroll_anchor()
        .on_at_bottom_if(on_at_bottom)
        .on_selection_change(on_selection)
        .child(list)
}

pub fn diff_pane(content: El, lines: usize) -> El {
    const DIFF_LINE_HEIGHT: f32 = 18.0;
    rune::col()
        .w_full()
        .h(lines.clamp(2, 30) as f32 * DIFF_LINE_HEIGHT)
        .child(content)
}

fn tool_lines(lines: usize) -> f32 {
    // tool-call.css: --tool-call-line-unit and --tool-call-lines-{compact,large}.
    lines as f32 * 1.4 * tokens(dark()).text(TextRole::Mono).size
}

pub fn code(source: &str, language: &str, highlight: bool, wrap: bool) -> El {
    search_code(source, language, highlight, wrap, None)
}

pub fn search_code(
    source: &str,
    language: &str,
    highlight: bool,
    wrap: bool,
    query: Option<crate::timeline::search::Query<'_>>,
) -> El {
    let dark = dark();
    let spans = if highlight {
        codenomad_syntax_theme(&kit(dark), dark)
            .spans(&syntax::highlight(Some(language), source), 0)
    } else {
        Vec::new()
    };
    code_body(
        crate::timeline::search::ink(rich(source, spans), source, query),
        wrap,
    )
}

pub(crate) fn code_body(body: El, wrap: bool) -> El {
    use crate::layout::Layout;
    let body = body
        .font(tokens(dark()).text(TextRole::Mono))
        .by_line()
        .selectable(true)
        .literal_direction();
    let viewport = if wrap {
        rune::col()
            .full_width()
            .child(body.full_width().wrap_anywhere())
    } else {
        rune::col().full_width().scroll_x().child(body)
    };
    rune::col()
        .full_width()
        .inset_surface()
        .pad(Space::Sm)
        .child(viewport)
}

#[cfg(test)]
#[test]
fn prose_accent_scopes_markdown_style_colors_without_synthetic_highlights() {
    let source = "Plain **Lead** and [**Linked**](https://example.test) and `**code**`.\n\n```\n**fence**\n```";
    for dark in [false, true] {
        let k = kit(dark);
        let t = tokens(dark);
        let assistant_style = format!("{:?}", prose_style(&k, dark, true));
        assert!(
            assistant_style.contains("strong_weight: 400.0"),
            "assistant strong_weight must match Solid font-weight-regular: {assistant_style}"
        );
        assert!(
            assistant_style.contains(&format!(
                "strong_color: Some({:?})",
                t.color("message-assistant-border")
            )),
            "assistant strong_color must match message-assistant-border: {assistant_style}"
        );
        assert!(
            assistant_style.contains(&format!(
                "heading_color: Some({:?})",
                t.color("text-primary")
            )),
            "assistant heading_color must match text-primary: {assistant_style}"
        );

        let user_style = with_prose_accent(ProseAccent::User, || {
            format!("{:?}", prose_style(&k, dark, true))
        });
        assert!(
            user_style.contains("strong_weight: 400.0"),
            "user strong_weight must match Solid font-weight-regular: {user_style}"
        );
        assert!(
            user_style.contains(&format!(
                "strong_color: Some({:?})",
                t.color("message-user-border")
            )),
            "user strong_color must match message-user-border: {user_style}"
        );
        assert!(
            user_style.contains(&format!(
                "heading_color: Some({:?})",
                t.color("message-user-border")
            )),
            "user heading_color must match message-user-border: {user_style}"
        );

        assert_eq!(
            PROSE_ACCENT.with(std::cell::Cell::get),
            ProseAccent::Assistant
        );
        let (highlights, active_image) =
            prose_highlights(source, dark, None, &|_| ImageSearch::Inline);
        assert!(highlights.is_empty());
        assert_eq!(active_image, None);
    }
}

#[cfg(test)]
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

#[cfg(test)]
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

#[cfg(test)]
#[test]
fn hold_frame_invalidates_when_palette_or_contrast_changes_at_same_luminance() {
    use crate::palettes::{
        ColorField, ResolvedPalette, built_in, custom, increased_contrast, with_resolved,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    let first = built_in().iter().find(|p| p.dark).expect("dark palette");
    let second = built_in()
        .iter()
        .find(|p| p.dark && p.id != first.id)
        .expect("second dark palette");
    let contrast = increased_contrast(Some(first), true).expect("high-contrast variant");
    let custom_a = custom(Some("card-custom"), true, false, first.colors());
    let custom_b = custom(
        Some("card-custom"),
        true,
        false,
        first
            .colors()
            .with(ColorField::SurfaceBase, "#102820")
            .expect("valid hex"),
    );

    let builds = Rc::new(Cell::new(0usize));
    let mut rt = rune::Runtime::new(
        (Some(ResolvedPalette::BuiltIn(first)), Rc::clone(&builds)),
        |(palette, count), cx| {
            with_resolved(palette.clone(), || {
                crate::layout::render_with_dark(cx, true, |_| {
                    hold_frame("tool-card".into(), 1u8, || {
                        count.set(count.get() + 1);
                        rune::text("ok")
                    })
                })
            })
        },
        (400.0, 200.0),
        rune::Env::new(true, 1.0),
    );

    rt.frame(0.02);
    assert_eq!(builds.get(), 1);

    rt.frame(0.02);
    assert_eq!(builds.get(), 1, "same palette must reuse hold_frame memo");

    rt.update(|state, _| state.0 = Some(ResolvedPalette::BuiltIn(second)));
    rt.frame(0.02);
    assert_eq!(
        builds.get(),
        2,
        "switching built-in dark palette must rebuild"
    );

    rt.update(|state, _| state.0 = Some(ResolvedPalette::BuiltIn(contrast)));
    rt.frame(0.02);
    assert_eq!(builds.get(), 3, "toggling high contrast must rebuild");

    rt.update(|state, _| state.0 = Some(custom_a));
    rt.frame(0.02);
    assert_eq!(builds.get(), 4, "switching to custom palette must rebuild");

    rt.update(|state, _| state.0 = Some(custom_b));
    rt.frame(0.02);
    assert_eq!(
        builds.get(),
        5,
        "editing custom palette colors must rebuild"
    );
}

#[cfg(test)]
#[test]
fn prose_renders_task_checkboxes_aligned_tables_and_currency_safe_math() {
    let source = concat!(
        "- [x] Done task\n",
        "- [ ] Open task\n\n",
        "| Left | Center | Right |\n",
        "|:-----|:------:|------:|\n",
        "| L | C | R |\n\n",
        "Formula $x^2 + \\alpha = \\beta$ costs $10.00 (range $0.60 to $12.50, 0,04 $US).\n\n",
        "$$\\sum_{i=1}^n i = \\frac{n(n+1)}{2}$$"
    );
    let mut rt = rune::Runtime::new(
        source,
        |source, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                prose(
                    source,
                    false,
                    false,
                    true,
                    None,
                    |_: &mut &str, _, _| {},
                    |_: &mut &str, _, _, _| {},
                    |_| None,
                    |_, _| true,
                    |card, _| card,
                    |card, _| card,
                )
            })
        },
        (720.0, 500.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.02);

    let checkboxes: Vec<_> = rt
        .elements()
        .into_iter()
        .filter(|el| el.role == "checkbox")
        .collect();
    assert_eq!(checkboxes.len(), 2, "must render both GFM task checkboxes");

    let a11y_json = rt.accessibility_json();
    let a11y = a11y_json.to_string();
    fn collect_checkboxes<'a>(v: &'a serde_json::Value, out: &mut Vec<&'a serde_json::Value>) {
        if v.get("role").and_then(|r| r.as_str()) == Some("check-box") {
            out.push(v);
        }
        if let Some(children) = v.get("children").and_then(|c| c.as_array()) {
            for child in children {
                collect_checkboxes(child, out);
            }
        }
    }
    let mut cb_nodes = Vec::new();
    collect_checkboxes(&a11y_json, &mut cb_nodes);
    assert_eq!(
        cb_nodes.len(),
        2,
        "must expose two checkbox a11y nodes: {a11y}"
    );
    let is_checked = |node: &serde_json::Value| {
        node.get("toggled")
            .and_then(|v| v.as_str())
            .is_some_and(|s| s.eq_ignore_ascii_case("true"))
            || node
                .get("states")
                .and_then(|s| s.as_array())
                .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some("checked")))
    };
    assert!(
        is_checked(cb_nodes[0]) && !is_checked(cb_nodes[1]),
        "first task must be checked and second unchecked: {cb_nodes:?}"
    );
    let plain_a11y = a11y.replace(['\u{2066}', '\u{2069}'], "");
    assert!(
        plain_a11y.contains("x² + α = β"),
        "inline math must render Unicode math"
    );
    assert!(
        plain_a11y.contains("$10.00")
            && plain_a11y.contains("$0.60 to $12.50")
            && plain_a11y.contains("0,04 $US"),
        "monetary dollar amounts must remain untouched: {plain_a11y}"
    );
    assert!(
        plain_a11y.contains("∑ᵢ₌₁ⁿ i = n(n+1)/2"),
        "display math block must render cleanly"
    );
    let parsed = parse(&literal_breaks(source));
    let table = parsed.iter().find_map(|b| match b {
        Block::Table(t) => Some(t),
        _ => None,
    });
    assert_eq!(
        table.map(|t| t.align.as_slice()),
        Some([rune::Align::Start, rune::Align::Center, rune::Align::End].as_slice()),
        "table column alignments must preserve Left/Center/Right"
    );
}

#[cfg(test)]
#[test]
fn markdown_ba56_ba62_ba59_ba42_ba61_parity() {
    let source = concat!(
        "1. First item with `inline_code` inside\n",
        "   - Nested bullet item\n",
        "2. Second plain item\n\n",
        "| Col | Val |\n",
        "| --- | --- |\n",
        "| A | 1 |\n",
        "| B | 2 |\n\n",
        "```rust\n",
        "let greeting = \"hello\";\n",
        "```\n"
    );
    let dark = true;
    let k = kit(dark);
    let t = tokens(dark);
    let style = prose_style(&k, dark, true);
    let dbg = format!("{style:?}");

    // BA59: body font scaled slightly (~13.35px) to match Solid Chromium 13px advance.
    assert!(
        dbg.contains("size: 13.35"),
        "BA59: markdown body size should be ~13.35px: {dbg}"
    );
    for dark in [false, true] {
        let t = tokens(dark);
        let style = prose_style(&kit(dark), dark, true);
        let dbg = format!("{style:?}");
        assert!(dbg.contains(&format!("code_bg: {:?}", t.color("surface-muted"))));
        assert!(dbg.contains(&format!(
            "inline_code_text: Some({:?})",
            t.color("text-primary")
        )));
        assert!(dbg.contains("inline_code_weight: 400.0"));
    }
    // BA61: code block line-height 19px and off-white strings (not green).
    assert!(
        dbg.contains("line_height: 19.0"),
        "BA61: code block line-height must be 19px: {dbg}"
    );
    let stheme = codenomad_syntax_theme(&k, dark);
    let str_col = stheme.color(syntax::Syntax::String);
    assert!(
        str_col.r > 0.55
            && str_col.g > 0.55
            && str_col.b > 0.55
            && (str_col.g - str_col.r).abs() < 0.1,
        "BA61: dark code block string color must be off-white (not green): {str_col:?}"
    );

    // Layout checks in a 720px viewport for BA56 (lists) & BA62 (content-fitted grid table).
    let mut rt = rune::Runtime::new(
        source,
        |source, cx| {
            crate::layout::render_with_dark(cx, true, |_| {
                prose(
                    source,
                    false,
                    false,
                    true,
                    None,
                    |_: &mut &str, _, _| {},
                    |_: &mut &str, _, _, _| {},
                    |_| None,
                    |_, _| true,
                    |card, _| card,
                    |card, _| card,
                )
            })
        },
        (720.0, 600.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.02);
    let elements = rt.elements();

    // BA56: ordered list markers are white body font and baseline-aligned even with inline code.
    let marker1 = elements
        .iter()
        .find(|el| el.role == "list-marker" && el.text.as_deref() == Some("1."))
        .expect("ordered marker 1.");
    assert_eq!(
        marker1.text_color,
        Some(t.color("text-primary")),
        "BA56: ordered list marker must be white (text-primary)"
    );
    assert!(
        (marker1.rect[2] - 24.0).abs() <= 0.5,
        "BA56: ordered list marker column width should be 24px (1.5rem), got {:?}",
        marker1.rect
    );
    let item1_text = elements
        .iter()
        .find(|el| el.text.as_deref().is_some_and(|s| s.contains("First item")))
        .expect("first list item text");
    assert!(
        (marker1.rect[1] - item1_text.rect[1]).abs() <= 1.0,
        "BA56: ordered marker 1. must align vertically with item text containing inline code: marker={:?} text={:?}",
        marker1.rect,
        item1_text.rect
    );
    // BA56: nested unordered bullet renders as a solid round disc in primary ink.
    let disc = elements
        .iter()
        .find(|el| el.radius >= 900.0 && el.fill == t.color("text-primary"))
        .expect("BA56: nested unordered bullet must render as a solid white round disc");
    assert!(
        disc.rect[2] >= 4.0 && disc.rect[2] <= 8.0,
        "BA56: bullet disc diameter should be ~5-6px, got {:?}",
        disc.rect
    );

    // BA62 + BA94: short 2-column table sizes to content (< 360px in a 720px viewport) with
    // square corners (radius 0.0) and horizontal + vertical grid rules.
    let table_el = elements
        .iter()
        .find(|el| el.role == "table")
        .expect("rendered markdown table");
    assert!(
        table_el.rect[2] < 360.0,
        "BA62: short 2-column table must size to content instead of stretching to 720px, got {:?}",
        table_el.rect
    );
    assert_eq!(
        table_el.radius, 0.0,
        "BA94: markdown table must keep square corners (0.0), got {}",
        table_el.radius
    );
    let table_prefix = format!("{}/", table_el.path);
    let header_row = elements
        .iter()
        .find(|el| el.path.starts_with(&table_prefix) && el.key.as_deref() == Some("th"))
        .expect("markdown table header row");
    assert_eq!(
        header_row.fill,
        t.color("surface-secondary"),
        "BA62: markdown table header row must keep surface-secondary fill"
    );
    assert_eq!(
        header_row.radius, 0.0,
        "BA94: markdown table header row must keep square corners (0.0)"
    );
    let body_row = elements
        .iter()
        .find(|el| el.path.starts_with(&table_prefix) && el.key.as_deref() == Some("r0"))
        .expect("markdown table body row");
    for row in [header_row, body_row] {
        assert!((35.0..=37.0).contains(&row.rect[3]), "{:?}", row.rect);
    }
    let has_col_rule = elements.iter().any(|el| {
        el.path.starts_with(&table_prefix)
            && el.key.as_deref() == Some("rule")
            && el.fill == t.color("border-divider")
    });
    let has_row_rule = elements
        .iter()
        .any(|el| el.path.starts_with(&table_prefix) && el.key.as_deref() == Some("s0"));
    let has_end_rule = elements
        .iter()
        .any(|el| el.path.starts_with(&table_prefix) && el.key.as_deref() == Some("s-end"));
    assert!(
        has_col_rule && has_row_rule && has_end_rule,
        "BA62: markdown table must draw horizontal row rules, bottom rule, and vertical column rules"
    );
}

#[test]
fn deep_heading_splits_preserve_indices_ref_defs_streaming_fences_highlights_and_nested_levels() {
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
    assert!(slice[..prefix].contains("[a\\]b]: https://example.test/one \"Title \\\"Quoted\\\"\""));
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
