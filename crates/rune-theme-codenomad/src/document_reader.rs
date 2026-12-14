use crate::{Length, Space, TextRole, Tokens, kit, layout::Layout, tokens};
use rune::{El, Icon, ScrollSpec, TextStyle};
pub use rune_kit::markdown::CodeFrame;
use rune_kit::markdown::{Block, parse};
use rune_kit::{MarkdownStyle, code_editor, syntax};

mod details;
pub mod editor;
#[cfg(test)]
mod image_tests;
pub(crate) mod mermaid_limit;
mod toolbar;
pub use details::DetailsState;
pub use toolbar::{PAPERCLIP, attach_button, copy_button, search_bar, search_button, wrap_button};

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
            if wrap {
                view.hover_scrollbar()
            } else {
                view.hover_scrollbars_xy()
            }
        },
    )
}

pub fn surface(dark: bool) -> El {
    rune::col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(tokens(dark).color("surface-canvas"))
        .color(tokens(dark).color("text-primary"))
}
pub fn pages(history: El, reader: Option<El>) -> El {
    rune::col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(reader.unwrap_or(history))
}
pub use crate::generated_layout::DRAWER_GEOMETRY;
pub fn split(main: El, tree: Option<El>, width: f32, expanded: bool) -> El {
    let minimum = crate::interruption::history_minimum(expanded);
    let main = main.grow(1.0).min_w(0.0).min_h(minimum);
    rune::row()
        .w_full()
        .h_full()
        .min_h(minimum)
        .grow(1.0)
        .child(main)
        .children(tree.map(|tree| rune::col().w(width).h_full().min_h(0.0).child(tree)))
}
pub fn image<S: 'static>(
    image: &rune::Image,
    path: &str,
    locale: &str,
    zoom: &rune_kit::image_zoom::StageZoom,
    lens: impl for<'a> Fn(&'a mut S) -> &'a mut rune_kit::image_zoom::StageZoom + 'static,
) -> El {
    let Some(natural) = image.intrinsic_size() else {
        return rune::el();
    };
    let pixels = rune::el()
        .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
        .instant_changes()
        .role("img")
        .label(path);
    let [out, fit, into, group] = crate::attachment::zoom_labels(locale);
    let stage = rune_kit::image_zoom::Stage::new(lens, natural, pixels)
        .grows(
            path.rsplit('.')
                .next()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("svg")),
        )
        .labels(into, out, fit, group);
    let kit = kit(crate::layout::dark());
    let key = format!("file-image-{:?}", image.id());
    let [_, top, width, height] = rune::memo::layout(&key).unwrap_or_default();
    if width <= 0.0 || height <= 0.0 {
        // Measure the first frame without clamping a returning reader's saved pan to zero.
        return stage.build_auto(&Default::default(), &kit).key(key);
    }
    // Kit clamps pan to the fitted footprint. Fit above the floating controls
    // so the bottom edge stays reachable even at maximum pan.
    let available = rune::memo::layout_in(&key, "preview-controls")
        .map_or(height, |bar| (bar[1] - top).max(0.0));
    stage
        .build(zoom, &kit, [width, available])
        .h_full()
        .min_w(0.0)
        .key(key)
}
pub fn header(
    title: &str,
    directory: &str,
    status: Option<&str>,
    actions: Vec<El>,
    close: Option<El>,
) -> El {
    let t = tokens(crate::layout::dark());
    let metric = |name| t.metric("readerHeader", name).px();
    let gap = metric("columnGap");
    let heading_h = t.metric("readerTitle", "lineHeight").px()
        + t.metric("readerHeading", "rowGap").px()
        + t.metric("readerDirectory", "lineHeight").px();
    let mut title_el = rune::text(title)
        .truncate()
        .literal_direction()
        .font(font(t, "readerTitle"));
    if !title.is_empty() {
        title_el = title_el.help(title);
    }
    let subtitle_text = status.map_or_else(
        || directory.to_owned(),
        |label| {
            if directory.is_empty() {
                label.to_owned()
            } else {
                format!("{directory} · {label}")
            }
        },
    );
    let mut subtitle_el = rune::text(subtitle_text.clone())
        .truncate()
        .literal_direction()
        .color(t.color("text-muted"))
        .font(font(t, "readerDirectory"));
    if !subtitle_text.is_empty() {
        subtitle_el = subtitle_el.help(subtitle_text);
    }
    let heading = rune::col()
        .grow(1.0)
        .shrink()
        .min_w(t.metric("readerHeading", "minWidth").px())
        .gap(t.metric("readerHeading", "rowGap").px())
        .child(title_el)
        .child(subtitle_el);
    let leading = rune::row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .items_center()
        .flex_wrap()
        .gap(gap)
        .child(heading)
        .children(actions);
    let close_slot = close.map(|btn| rune::row().min_h(heading_h).items_center().child(btn));
    rune::row()
        .items_start()
        .gap(gap)
        .w_full()
        .padding(metric("paddingTop"))
        .fill(t.color("surface-chrome"))
        .border_sides(
            [0.0, 0.0, metric("borderBottomWidth"), 0.0],
            t.color("border-divider"),
        )
        .border_layout()
        .child(leading)
        .children(close_slot)
}
fn font(t: &Tokens, role: &str) -> TextStyle {
    TextStyle::new(
        t.metric(role, "fontSize").px(),
        t.metric(role, "fontWeight").px(),
    )
    .lh(t.metric(role, "lineHeight").px())
}
pub fn eye<S: 'static>(
    dark: bool,
    label: &str,
    disabled: bool,
    active: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let glyph = kit(dark).glyph.eye;
    crate::icon_button::IconButton::toggle(glyph, label, active)
        .control_size(rune_kit::ControlSize::Regular)
        .disabled(disabled)
        .on_press_tx(press)
        .build_for(dark)
}
pub fn viewport(content: El, wrap: bool) -> El {
    let view = rune::col().w_full().grow(1.0).min_h(0.0);
    if wrap {
        view.scroll(ScrollSpec {
            stick_bottom: false,
        })
    } else {
        view.scroll_xy()
    }
    .child(content)
}
pub fn rendered_viewport(dark: bool, content: El) -> El {
    focus_scroll(dark, viewport(content, true))
}
pub fn html_preview_viewport(dark: bool, key: &'static str, label: &str) -> El {
    let t = tokens(dark);
    rune::col()
        .key(key)
        .role("document")
        .label(label)
        .full_width()
        .grow(1.0)
        .min_h(0.0)
        .fill(t.color("surface-canvas"))
}
fn focus_scroll(dark: bool, viewport: El) -> El {
    let t = tokens(dark);
    viewport.focusable(true).focus_ring(
        t.metric("windowIconFocus", "outlineWidth").px(),
        t.metric("windowIconFocus", "outlineOffset").px(),
        t.color("focus-ring-color"),
    )
}
fn source_spans(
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

fn layer_search_spans(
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

pub fn source(dark: bool, path: &str, text: &str, wrap: bool, view_width: Option<f32>) -> El {
    source_with_highlights(dark, path, text, wrap, view_width, None)
}

const MIN_GUTTER_DIGITS: usize = 5;

fn line_count(contents: &str) -> usize {
    contents.as_bytes().iter().filter(|&&c| c == b'\n').count() + 1
}

fn digit_count(n: usize) -> usize {
    if n < 10 { 1 } else { (n.ilog10() as usize) + 1 }
}

pub fn source_with_highlights(
    dark: bool,
    path: &str,
    text: &str,
    wrap: bool,
    view_width: Option<f32>,
    highlights: Option<SearchHighlights<'_>>,
) -> El {
    let style = source_font(dark);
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
pub fn source_view(dark: bool, content: El, wrap: bool) -> El {
    let t = tokens(dark);
    focus_scroll(dark, viewport(content, wrap))
        .key("file-source-scroll")
        .fill(t.color("surface-inset"))
        .px(t.space(Space::Sm).px())
}
pub fn source_font(dark: bool) -> TextStyle {
    let t = tokens(dark);
    // Monaco uses 13px and the default 1.5 line height, rounded down.
    let mut style = t.text(TextRole::Mono);
    style.size = 13.0;
    style.line_height = 19.0;
    style
}
fn gutter_width(style: TextStyle, lines: usize) -> f32 {
    rune::text::advance("00000", style).max(rune::text::advance(&lines.to_string(), style))
}
fn wrapped_rows(line: &str, style: TextStyle, width: Option<f32>) -> usize {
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
fn gutter_palette_key(dark: bool) -> (usize, Option<crate::palettes::PaletteKey>) {
    (
        crate::palette_index(dark),
        crate::palettes::active(dark).map(|palette| palette.cache_key()),
    )
}
fn gutter_style(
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
pub fn source_width(dark: bool, view: f32) -> f32 {
    view - 2.0 * tokens(dark).space(Space::Sm).px()
}
pub fn mermaid_frame(dark: bool, content: El) -> El {
    rune::col()
        .w_full()
        .fill(tokens(dark).color("surface-inset"))
        .pad(Space::Md)
        .child(content)
}
pub fn mermaid_fallback(dark: bool, message: Option<&str>, source: &str) -> El {
    let t = tokens(dark);
    rune::col()
        .children(message.map(|message| {
            crate::feedback::Feedback::inline(crate::feedback::FeedbackTone::Info, message)
                .role("alert")
                .build_for(dark)
        }))
        .child(
            rune::text(source)
                .key("file-source-text")
                .selectable(true)
                .literal_direction()
                .font(t.text(TextRole::Mono)),
        )
}
/// Kit's independent combined layout budget (`nodes + edges + subgraphs`).
pub(crate) const MERMAID_MAX_ITEMS: usize = 1_500;

fn markdown_style(dark: bool) -> Box<MarkdownStyle> {
    let t = tokens(dark);
    let body = TextStyle::new(
        t.metric("readerMarkdown", "fontSize").px(),
        t.metric("readerMarkdown", "fontWeight").px(),
    )
    .lh(t.metric("readerMarkdown", "lineHeight").px());
    let base =
        crate::markdown::codenomad_markdown_style(&kit(dark), dark, t.color("border-base"), true);
    // Match Solid `.markdown-body` for E5 file preview: reader body metrics, primary ink for
    // list markers and H4+, and outside CSS discs with 1.5 rem (24 px) indent.
    Box::new(
        (*base)
            .body_font(body)
            .muted(t.color("text-primary"))
            .list_markers_outside(true),
    )
}
#[allow(clippy::too_many_arguments)]
pub fn markdown<S: 'static>(
    dark: bool,
    text: &str,
    viewport_width: Option<f32>,
    diagram_label: &'static str,
    details_label: &str,
    details_state: DetailsState,
    open: impl Fn(&mut S, &str, &mut rune::Tx) + 'static,
    wrap: impl Fn((usize, usize), &str) -> bool + 'static,
    code_header: impl Fn(usize, &CodeFrame<'_>) -> El + 'static,
    image: impl Fn(&str) -> Option<rune::Image> + 'static,
) -> El {
    let open = std::rc::Rc::new(open);
    let wrap = std::rc::Rc::new(wrap);
    let code_header = std::rc::Rc::new(code_header);
    let image = std::rc::Rc::new(image);
    details::render::<S>(
        dark,
        text,
        details_label,
        details_state,
        move |section, text| {
            let (open, wrap, code_header, image) = (
                open.clone(),
                wrap.clone(),
                code_header.clone(),
                image.clone(),
            );
            let source = crate::markdown::file_markdown(text);
            let mut style = markdown_style(dark);
            if let Some(width) = viewport_width {
                *style = (*style)
                    .text_width((width - 2.0 * tokens(dark).space(Space::Lg).px()).max(1.0));
            }
            crate::markdown::render_document_markdown(
                dark,
                source.as_ref(),
                *style,
                diagram_label,
                open,
                std::rc::Rc::new(move |index: usize, src: &str| wrap((section, index), src)),
                std::rc::Rc::new(move |code: &CodeFrame<'_>| code_header(section, code)),
                image,
            )
        },
    )
}
pub fn markdown_image_sources(text: &str) -> Vec<String> {
    fn collect(blocks: Vec<Block>, found: &mut Vec<String>) {
        for block in blocks {
            match block {
                Block::Image { src, .. } => found.push(src),
                Block::Quote(items) => collect(items, found),
                Block::List { items, .. } => {
                    for item in items {
                        collect(item, found);
                    }
                }
                _ => {}
            }
        }
    }
    if !text.contains("![") {
        return Vec::new();
    }
    let mut found = Vec::new();
    details::image_sources(text, &mut |part| collect(parse(part), &mut found));
    let mut seen = std::collections::HashSet::new();
    found.retain(|source| seen.insert(source.clone()));
    found
}
pub fn code_header(dark: bool, language: &str, wrap: El, copy: El) -> El {
    let t = tokens(dark);
    let size = t.number("font-size-xs").px();
    let line = t.number("line-height-tight").px();
    let label_font = TextStyle::new(size, t.number("font-weight-semibold").px()).lh(size * line);
    rune::row()
        .w_full()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .fill(t.color("surface-secondary"))
        .child(
            rune::text(language.to_uppercase())
                .grow(1.0)
                .font(label_font),
        )
        .child(wrap)
        .child(copy)
}
pub fn code_copy<S: 'static>(
    dark: bool,
    label: &str,
    copy: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    crate::icon_button::IconButton::action(&workspace_icons::COPY, label)
        .control_size(rune_kit::ControlSize::Regular)
        .activate_on_space(false)
        .build_copy(dark, copy)
}
use crate::workspace_tree::icons as workspace_icons;
pub enum MermaidFallback {
    Loading,
    Failed,
}

pub(crate) fn fit_diagram(style: MarkdownStyle, width: Option<f32>) -> MarkdownStyle {
    // Let Kit turn wide flowcharts first, then fit even the widest remaining branch.
    match width {
        Some(w) if w.is_finite() && w > 0.0 => style.diagram_max_width(w).diagram_min_scale(0.0),
        _ => style,
    }
}

fn mermaid_style(dark: bool, key: &str) -> MarkdownStyle {
    let t = tokens(dark);
    let style = (*markdown_style(dark)).diagram_surface(
        t.color("surface-inset"),
        rune::Color::TRANSPARENT,
        t.color("surface-inset"),
    );
    // Measure the stable body, including while the web worker is drawing and source is shown.
    let width = rune::memo::layout_with(key, |rect| rect[2]);
    fit_diagram(style, width.map(|w| w - 2.0 * t.space(Space::Md).px()))
}

/// Keep the outer code frame's source, copy action and search highlights. Kit
/// owns the live drawing and retains the last valid frame for this fence only.
#[inline(never)]
pub fn streaming_mermaid(
    dark: bool,
    text: &str,
    key: &str,
    line_ended: bool,
) -> Result<El, MermaidFallback> {
    if mermaid_limit::over_limit(text) || !rune_kit::mermaid::may_draw(text) {
        return Err(MermaidFallback::Loading);
    }
    // Keep the entire source inside one open fence, including embedded backticks.
    let longest = text
        .lines()
        .map(|line| line.trim_start().bytes().take_while(|&b| b == b'`').count())
        .max()
        .unwrap_or(0);
    let fence = "`".repeat(3.max(longest + 1));
    let drawn = std::rc::Rc::new(std::cell::Cell::new(false));
    let painted = drawn.clone();
    let eol = if line_ended { "\n" } else { "" };
    let preview = rune_kit::Markdown::new(format!("{fence}mermaid\n{text}{eol}"))
        .key(key)
        .streaming(true)
        .streaming_motion(false)
        .diagram_frame(move |card, _| {
            painted.set(true);
            card
        })
        .render(&mermaid_style(dark, key));
    drawn
        .get()
        .then_some(preview)
        .ok_or(MermaidFallback::Loading)
}

pub fn mermaid(dark: bool, text: &str, key: &str) -> Result<El, MermaidFallback> {
    if mermaid_limit::over_limit(text) {
        return Err(MermaidFallback::Failed);
    }
    rune_kit::mermaid::try_render(text, &mermaid_style(dark, key)).map_err(|error| match error {
        rune_kit::mermaid::MermaidError::ModuleUnavailable => MermaidFallback::Loading,
        _ => MermaidFallback::Failed,
    })
}

#[cfg(test)]
mod mermaid_tests {
    use super::*;

    fn chain_flowchart(edges: usize) -> String {
        let mut source = String::from("flowchart LR\n");
        for i in 0..edges {
            source.push_str(&format!("  N{i} --> N{}\n", i + 1));
        }
        source
    }

    #[test]
    fn mermaid_renders_500_edges_and_keeps_501_as_source() {
        assert!(mermaid(false, &chain_flowchart(500), "chart").is_ok());
        assert!(matches!(
            mermaid(false, &chain_flowchart(501), "chart"),
            Err(MermaidFallback::Failed)
        ));

        for (edges, preview) in [(500, true), (501, false)] {
            let md = format!("```mermaid\n{}```", chain_flowchart(edges));
            let mut rt = rune::Runtime::new(
                md,
                |md, _| {
                    markdown(
                        false,
                        md,
                        None,
                        "Mermaid diagram",
                        "Details",
                        DetailsState::default(),
                        |_: &mut String, _, _| {},
                        |_, _| false,
                        |_, _| rune::el(),
                        |_| None,
                    )
                },
                (880.0, 520.0),
                rune::Env::new(false, 1.0),
            );
            rt.frame(0.02);
            assert_eq!(
                rt.elements()
                    .iter()
                    .any(|el| el.label.as_deref() == Some("Mermaid diagram")),
                preview
            );
            if !preview {
                assert!(rt.accessibility_json().to_string().contains("flowchart LR"));
            }
        }
    }

    #[test]
    fn gutter_memo_key_invalidates_when_palette_changes_at_same_luminance() {
        use crate::palettes::{
            ColorField, built_in, custom, increased_contrast, with_palette, with_resolved,
        };

        let first = built_in().iter().find(|p| p.dark).expect("dark palette");
        let second = built_in()
            .iter()
            .find(|p| p.dark && p.id != first.id)
            .expect("second dark palette");
        let contrast = increased_contrast(Some(first), true).expect("high-contrast variant");

        let key_first = with_palette(Some(first), || gutter_palette_key(true));
        let key_second = with_palette(Some(second), || gutter_palette_key(true));
        let key_contrast = with_palette(Some(contrast), || gutter_palette_key(true));
        assert_ne!(key_first, key_second);
        assert_ne!(key_first, key_contrast);

        let base_colors = first.colors();
        let muted_colors = base_colors
            .with(ColorField::TextMuted, "#C8A0FF")
            .expect("valid muted color");
        let custom_a = custom(Some("custom-gutter"), true, false, base_colors);
        let custom_b = custom(Some("custom-gutter"), true, false, muted_colors);
        let key_a = with_resolved(Some(custom_a), || gutter_palette_key(true));
        let key_b = with_resolved(Some(custom_b), || gutter_palette_key(true));
        assert_ne!(key_a, key_b);
    }

    #[test]
    fn search_highlights_layer_backgrounds_without_dropping_syntax_colors() {
        let fg = tokens(true).color("accent-primary");
        let syntax = vec![(0..6, fg)];
        let ranges = vec![3..9, 12..17];
        let spans = layer_search_spans(
            true,
            22,
            &syntax,
            Some(SearchHighlights {
                ranges: &ranges,
                active: Some(1),
            }),
        );
        let outside = spans
            .iter()
            .find(|s| s.start == 0 && s.end == 3)
            .expect("syntax outside match");
        assert_eq!(outside.color, Some(fg));
        assert_eq!(outside.bg, None);

        let overlap = spans
            .iter()
            .find(|s| s.start == 3 && s.end == 6)
            .expect("syntax overlapping inactive match");
        assert_eq!(overlap.color, Some(fg));
        assert!(overlap.bg.is_some());

        let tail = spans
            .iter()
            .find(|s| s.start == 6 && s.end == 9)
            .expect("plain text inside inactive match");
        assert_eq!(tail.color, None);
        assert_eq!(tail.bg, overlap.bg);

        let active = spans
            .iter()
            .find(|s| s.start == 12 && s.end == 17)
            .expect("active match span");
        assert_eq!(
            active.bg,
            Some(tokens(true).color("transcript-search-active"))
        );
        assert_eq!(
            active.color,
            Some(tokens(true).color("transcript-search-active-ink"))
        );
        assert_eq!(
            overlap.bg,
            Some(tokens(true).color("transcript-search-mark"))
        );
        assert_ne!(
            active.bg, overlap.bg,
            "active match background must differ from inactive matches"
        );
    }

    #[test]
    fn markdown_style_preserves_e5_file_preview_tokens() {
        for dark in [false, true] {
            let t = tokens(dark);
            let style = markdown_style(dark);
            let debug = format!("{style:?}");
            let expected_body = TextStyle::new(
                t.metric("readerMarkdown", "fontSize").px(),
                t.metric("readerMarkdown", "fontWeight").px(),
            )
            .lh(t.metric("readerMarkdown", "lineHeight").px());
            assert!(
                debug.contains("list_outside: true"),
                "E5 file preview must keep outside list markers: {debug}"
            );
            assert!(
                debug.contains(&format!("muted: {:?}", t.color("text-primary"))),
                "E5 file preview must keep primary ink for list markers and H4+: {debug}"
            );
            assert!(
                debug.contains(&format!("code_block_border: {:?}", t.color("border-base"))),
                "E5 file preview must keep border-base on code blocks: {debug}"
            );
            assert!(
                debug.contains(&format!("body: {expected_body:?}")),
                "E5 file preview must keep readerMarkdown body font: {debug}"
            );
        }
    }

    #[test]
    fn readonly_source_uses_code_editor_gutter_and_preserves_text_key() {
        struct Scene {
            text: String,
            wrap: bool,
        }
        fn view(s: &Scene, _: &mut rune::Cx<Scene>) -> El {
            surface(true).child(source(true, "main.rs", &s.text, s.wrap, Some(220.0)))
        }
        let mut rt = rune::Runtime::new(
            Scene {
                text: "fn main() {}\n".into(),
                wrap: false,
            },
            view,
            (220.0, 200.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.02);
        let nodes = rt.elements();
        let gutter = nodes
            .iter()
            .find(|el| el.key.as_deref() == Some("gutter"))
            .expect("code_editor gutter");
        let numbers = nodes
            .iter()
            .find(|el| el.key.as_deref() == Some("gutter-numbers"))
            .expect("code_editor gutter numbers");
        let body = nodes
            .iter()
            .find(|el| el.key.as_deref() == Some("file-source-text"))
            .expect("selectable source text");
        assert_eq!(numbers.text.as_deref(), Some("1\n2"));
        assert_eq!(body.text.as_deref(), Some("fn main() {}\n"));
        assert!(body.rect[0] > gutter.rect[0]);
        assert!(
            !rt.accessibility_json()
                .to_string()
                .contains("gutter-numbers")
        );

        rt.update(|s, _| {
            s.text = format!("{}\ntail", "a".repeat(200));
            s.wrap = true;
        });
        rt.frame(0.02);
        let numbers = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("gutter-numbers"))
            .expect("wrapped gutter numbers");
        let gutter_text = numbers.text.as_deref().expect("gutter text");
        assert!(
            gutter_text.starts_with("1\n\n") && gutter_text.ends_with("\n2"),
            "wrapped read-only gutter must leave continuation rows blank: {gutter_text:?}"
        );
    }

    #[test]
    fn header_keeps_close_in_viewport_and_title_readable_with_many_actions_at_460px() {
        const LONG_TITLE: &str =
            "packages/rune-app/src/files/very/deeply/nested/document_reader_header_example.rs";
        const DIRECTORY: &str = "D:/CodeNomad/workspace/subdir";
        const STATUS: &str = "Collapsed · Read-only";
        let expected_subtitle = format!("{DIRECTORY} · {STATUS}");
        let mut rt = rune::Runtime::new(
            (),
            |_, cx| {
                crate::layout::render_with_dark(cx, true, |_| {
                    let actions: Vec<El> = vec![
                        crate::git_panel::toolbar_button("Refresh", false, |_: &mut (), _| {}),
                        crate::git_panel::toolbar_button("Show source", false, |_: &mut (), _| {}),
                        editor::save(true, "Save", "Ctrl+S", false, |_: &mut (), _| {}),
                        crate::git_panel::toolbar_button("Fold all", false, |_: &mut (), _| {}),
                        crate::git_panel::toolbar_button("Unfold all", false, |_: &mut (), _| {}),
                        crate::git_panel::toolbar_button("Edit", false, |_: &mut (), _| {}),
                        search_button(true, "Search", false, |_: &mut (), _| {}),
                        copy_button(true, "Copy", false, |_: &mut (), _| {}),
                        wrap_button(true, "Wrap", false, |_: &mut (), _| {}),
                        attach_button(true, "Attach", |_: &mut (), _| {}),
                    ];
                    let close = crate::window_control::close_button(
                        crate::window_control::CloseKind::Window,
                        "Back to conversation",
                        |_: &mut (), _| {},
                    )
                    .key("file-close");
                    header(LONG_TITLE, DIRECTORY, Some(STATUS), actions, Some(close))
                        .key("doc-header")
                })
            },
            (460.0, 200.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let nodes = rt.elements();
        let close = nodes
            .iter()
            .find(|el| el.key.as_deref() == Some("file-close"))
            .expect("file-close button");
        let title_el = nodes
            .iter()
            .find(|el| el.text.as_deref() == Some(LONG_TITLE))
            .expect("header title");
        let subtitle_el = nodes
            .iter()
            .find(|el| el.text.as_deref() == Some(expected_subtitle.as_str()))
            .expect("header subtitle");
        assert!(
            close.rect[0] >= 0.0 && close.rect[0] + close.rect[2] <= 460.5,
            "file-close must stay inside the 460px viewport: {:?}",
            close.rect
        );
        assert!(
            close.rect[1] < 24.0,
            "file-close must stay pinned at the top right row: {:?}",
            close.rect
        );
        assert!(
            title_el.rect[2] >= 90.0,
            "title must retain readable width instead of collapsing to 0: {:?}",
            title_el.rect
        );
        assert_eq!(title_el.help.as_deref(), Some(LONG_TITLE));
        assert_eq!(
            subtitle_el.help.as_deref(),
            Some(expected_subtitle.as_str()),
            "subtitle tooltip must include both directory and status"
        );
    }
}
