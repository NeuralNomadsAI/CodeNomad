use crate::{Length, Space, TextRole, Tokens, kit, layout::Layout, tokens};
use rune::{El, Icon, ScrollSpec, TextStyle};
pub use rune_kit::markdown::CodeFrame;
use rune_kit::markdown::{Block, parse};
use rune_kit::{Markdown, MarkdownStyle, syntax};

mod details;
pub mod editor;
pub(crate) mod mermaid_limit;
mod toolbar;
pub use details::DetailsState;
pub use toolbar::{PAPERCLIP, attach_button, copy_button, search_bar, search_button, wrap_button};

#[derive(Clone, Copy)]
pub struct SearchHighlights<'a> {
    pub ranges: &'a [std::ops::Range<usize>],
    pub active: Option<usize>,
}

pub fn hold_source(key: &str, version: impl std::hash::Hash, build: impl FnOnce() -> El) -> El {
    rune::memo(
        key,
        (
            crate::layout::appearance_key(),
            rune::text::font_epoch(),
            version,
        ),
        build,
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
pub fn image(image: &rune::Image, label: &str) -> El {
    let Some([width, height]) = image.size() else {
        return rune::el();
    };
    // Intrinsic SVG metadata: https://github.com/anomalyco/rune/issues/1361.
    rune::col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .padding(tokens(crate::layout::dark()).space(Space::Lg).px())
        .center()
        .child(
            rune::el()
                .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
                .aspect_fit(width as f32 / height as f32)
                .max_w(width as f32)
                .max_h(height as f32)
                .role("img")
                .label(label),
        )
}
pub fn header(title: &str, directory: &str, status: Option<&str>, actions: Vec<El>) -> El {
    let t = tokens(crate::layout::dark());
    let metric = |name| t.metric("readerHeader", name).px();
    rune::row()
        .items_center()
        .gap(metric("columnGap"))
        .w_full()
        .flex_wrap()
        .padding(metric("paddingTop"))
        .fill(t.color("surface-chrome"))
        .border_sides(
            [0.0, 0.0, metric("borderBottomWidth"), 0.0],
            t.color("border-divider"),
        )
        .border_layout()
        .child(
            rune::col()
                .grow(1.0)
                .min_w(t.metric("readerHeading", "minWidth").px())
                .gap(t.metric("readerHeading", "rowGap").px())
                .child(rune::text(title).truncate().font(font(t, "readerTitle")))
                .child(
                    rune::text(status.map_or_else(
                        || directory.to_owned(),
                        |label| format!("{directory} · {label}"),
                    ))
                    .truncate()
                    .color(t.color("text-muted"))
                    .font(font(t, "readerDirectory")),
                ),
        )
        .children(actions)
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
    let k = &*kit(dark);
    let mut selected;
    let active_on = active && !disabled;
    let (k, active_fill) = if active_on {
        selected = k.clone();
        let t = tokens(dark);
        let (pressed, hover) = t.icon_toggle_active_fills();
        selected.c.hover = hover;
        selected.c.pressed = pressed;
        selected.c.icon_base = t.color("text-primary");
        selected.c.icon_muted = t.color("text-primary");
        selected.c.text_base = t.color("text-primary");
        selected.c.text_muted = t.color("text-primary");
        (&selected, Some(pressed))
    } else {
        (k, None)
    };
    let mut built = rune_kit::IconButton::new(k.glyph.eye)
        .label(label)
        .help(label)
        .disabled(disabled)
        .variant(rune_kit::IconButtonVariant::Ghost)
        .state(if disabled {
            rune_kit::State::Disabled
        } else {
            rune_kit::State::Rest
        })
        .on_press_tx(press)
        .build(k)
        .checked(active);
    if let Some(fill) = active_fill {
        built = built.fill(fill);
    }
    built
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
    let syntax: Vec<(std::ops::Range<usize>, rune::Color)> =
        syntax::highlight(syntax::lang_for_path(path), text)
            .into_iter()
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

pub fn source_with_highlights(
    dark: bool,
    path: &str,
    text: &str,
    wrap: bool,
    view_width: Option<f32>,
    highlights: Option<SearchHighlights<'_>>,
) -> El {
    let source = rune::rich(text, source_spans(dark, path, text, highlights))
        .key("file-source-text")
        .selectable(true)
        .literal_direction()
        .font(source_font(dark));
    let source = if wrap {
        source.grow(1.0).min_w(0.0).wrap_anywhere()
    } else {
        source
    };
    rune::row()
        .w_full()
        .literal_direction()
        .child(gutter(dark, text, wrap.then_some(view_width).flatten()))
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
fn gutter(dark: bool, contents: &str, view_width: Option<f32>) -> El {
    gutter_style(dark, contents, view_width, source_font(dark), 0.0)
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
    let lines = contents.as_bytes().iter().filter(|&&c| c == b'\n').count() + 1;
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
pub fn mermaid_error(dark: bool, message: &str, source: &str) -> El {
    let t = tokens(dark);
    rune::col()
        .child(
            rune::text(message)
                .role("alert")
                .font(t.text(TextRole::Small))
                .color(t.color("text-secondary")),
        )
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
            Markdown::new(crate::markdown::file_markdown(text).into_owned())
                .style(*markdown_style(dark))
                .tasks_read_only()
                .selectable(true)
                .scroll_wide(true)
                .code_wrap(move |index, source| wrap((section, index), source))
                .code_frame(move |body, code| {
                    rune::col()
                        .w_full()
                        .child(code_header(section, code))
                        .child(body)
                })
                .quote_frame(crate::markdown::blockquote_frame(dark))
                .on_link_tx(move |state, href, tx| open(state, href, tx))
                .images(move |source| image(source))
                .diagram_frame(move |diagram, _| diagram.label(diagram_label))
                .build(&kit(dark))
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
    let copy = std::rc::Rc::new(copy);
    let enter = copy.clone();
    rune_kit::IconButton::new(&workspace_icons::COPY)
        .variant(rune_kit::IconButtonVariant::GhostMuted)
        .label(label)
        .on_press_tx(move |s, tx| copy(s, tx))
        .build(&kit(dark))
        .on_key(move |s: &mut S, key, tx| {
            if key.key != rune::Key::Enter || key.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                enter(s, tx);
            }
            true
        })
}
use crate::workspace_tree::icons as workspace_icons;
pub fn mermaid(dark: bool, text: &str) -> Option<El> {
    if mermaid_limit::over_limit(text) {
        return None;
    }
    let t = tokens(dark);
    rune_kit::mermaid::render(
        text,
        &(*markdown_style(dark)).diagram_surface(
            t.color("surface-inset"),
            rune::Color::TRANSPARENT,
            t.color("surface-inset"),
        ),
    )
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
        assert!(mermaid(false, &chain_flowchart(500)).is_some());
        assert!(mermaid(false, &chain_flowchart(501)).is_none());

        for (edges, preview) in [(500, true), (501, false)] {
            let md = format!("```mermaid\n{}```", chain_flowchart(edges));
            let mut rt = rune::Runtime::new(
                md,
                |md, _| {
                    markdown(
                        false,
                        md,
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
}
