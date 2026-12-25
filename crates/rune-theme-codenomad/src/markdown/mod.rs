use crate::{kit, layout::dark, tokens};
use rune::El;
pub use rune_kit::markdown::ImageFrame;
use rune_kit::{CodeFrame, DiffFrame, Markdown, MarkdownStyle, MissingImage};

pub mod bare_paths;
mod blank_lines;
#[cfg(test)]
mod cache_tests;
mod highlight_cache;
mod html_presentation;
mod normalize;
mod panes;
mod plain;
mod search;
mod stream_cache;
mod style;
#[cfg(test)]
mod tests;

pub(crate) use normalize::{file_markdown, literal_breaks};
use normalize::{literal_breaks_with_images, push_escaped_image_fallback, push_escaped_markdown};
pub use panes::{
    code, copy_button, diff_pane, following_tool_pane, hold_frame, language_for_path, link_menu,
    search_code, steps_pane, tool_pane,
};
pub(crate) use panes::{code_body, code_viewport};
#[cfg(target_arch = "wasm32")]
pub use panes::{wake_on_web_renderer_load, web_renderers};
pub use plain::plain_text;
#[cfg(test)]
use search::prose_has_match;
use search::prose_ranges_with_images;
pub use search::{
    ImageSearch, LiftedImage, prose_has_highlight_with_images, prose_has_match_with_images,
    prose_lifted_images,
};
pub use style::{ProseAccent, with_prose_accent};
pub(crate) use style::{blockquote_frame, codenomad_markdown_style, prose_style};

/// Releases transient streaming Markdown prefix caches once the window settles at rest.
pub fn trim_rest_caches() {
    stream_cache::trim_for_rest();
}

/// Releases reloadable thread-local Markdown and syntax-highlighting caches under memory pressure.
pub fn trim_memory_pressure_caches() {
    stream_cache::trim_for_rest();
    highlight_cache::trim_for_memory_pressure();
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
    prose_with_images_and_bare_paths(
        source,
        None,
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
        None,
        // No picture is ever loaded here.
        MissingImage::AltText,
    )
}

type ProseHighlights = (
    Vec<(Vec<std::ops::Range<usize>>, rune_kit::markdown::Highlight)>,
    Option<String>,
);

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
            .stable_block_paths(true)
            .streaming(streaming),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkClick {
    Plain,
    External,
    Other,
}

/// Classifies a Markdown link activation from `Tx`: plain left-click / keyboard activation,
/// external open (Ctrl/Cmd-click or middle-click without Shift/Alt), or other modified clicks.
pub fn link_click(tx: &rune::Tx) -> LinkClick {
    if tx.by_keys() {
        return LinkClick::Plain;
    }
    let mods = tx.mods();
    if mods.shift || mods.alt {
        return LinkClick::Other;
    }
    match tx.button() {
        rune::PointerButton::Middle => LinkClick::External,
        rune::PointerButton::Primary if mods.ctrl || mods.cmd || mods.logo => LinkClick::External,
        rune::PointerButton::Primary => LinkClick::Plain,
        _ => LinkClick::Other,
    }
}

/// Dispatches a middle-button press and release at `(x, y)` on a test `Runtime`.
pub fn middle_click<S: 'static>(rt: &mut rune::Runtime<S>, x: f32, y: f32) {
    rt.button_down(x, y, rune::PointerButton::Middle);
    rt.button_up(x, y, rune::PointerButton::Middle);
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
    missing_image: MissingImage,
) -> Box<Markdown> {
    Box::new(
        (*md)
            .missing_image(missing_image)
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
    Markdown::new(source.to_owned())
        .style(style)
        .tasks_read_only()
        .selectable(true)
        .scroll_wide(true)
        .code_wrap(move |index, src| wrap(index, src))
        .code_frame(move |body, code| rune::col().w_full().child(code_header(code)).child(body))
        .quote_frame(blockquote_frame(dark))
        .on_link_tx(move |state, href, tx| open(state, href, tx))
        .images(move |src| image(src))
        .diagram_renderer(|src, ctx| {
            let style = crate::document_reader::fit_diagram(ctx.style.clone(), ctx.available_width);
            rune_kit::mermaid::render(src, &style)
        })
        .diagram_frame(move |diagram, _| diagram.label(diagram_label))
        .build(kit)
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
    prose_with_images_and_bare_paths(
        source,
        None,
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
        fallback_label,
        image_search_text,
        image,
        image_frame,
        None,
        MissingImage::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub fn prose_with_images_and_bare_paths<S: 'static>(
    source: &str,
    text_width: Option<f32>,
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
    bare_path_link: Option<&dyn Fn(&str, bool) -> Option<String>>,
    missing_image: MissingImage,
) -> El {
    let dark = dark();
    let kit = &*kit(dark);
    let mut style = prose_style(kit, dark, highlight);
    if let Some(width) = text_width {
        *style = (*style).text_width(width);
    }
    let normalized = literal_breaks_with_images(source, truncated, fallback_label);
    let source = match bare_path_link {
        Some(resolve) => bare_paths::rewrite_markdown(&normalized, resolve).into_owned(),
        None => normalized.into_owned(),
    };
    let user = style::PROSE_ACCENT.with(std::cell::Cell::get) == ProseAccent::User;
    let source = if user {
        blank_lines::keep(&source)
    } else {
        source
    };
    let (matches, active_image_key) = prose_highlights(&source, dark, query, image_search_text);
    let md = prose_markdown_base(source, style, matches, streaming);
    let md = prose_markdown_links(md, link, secondary, help);
    let md = prose_markdown_media(md, image, image_frame, active_image_key, missing_image);
    let el = prose_markdown_frames(md, dark, wrapped, frame, diff_frame, kit);
    if user {
        // The HTML hook runs only when a line was kept: that copy is plain text alone.
        el.selection_copy(|selection| blank_lines::copied(selection.text()))
            .selection_copy_html(|_| None)
    } else {
        el
    }
}
