use crate::{kit, layout::dark, tokens};
use rune::El;
pub use rune_kit::markdown::ImageFrame;
use rune_kit::{CodeFrame, DiffFrame, Markdown, MarkdownStyle};

pub mod bare_paths;
#[cfg(test)]
mod cache_tests;
mod highlight_cache;
mod html_presentation;
mod normalize;
mod panes;
mod search;
mod segments;
mod stream_cache;
mod style;
#[cfg(test)]
mod tests;

pub(crate) use normalize::{file_markdown, literal_breaks};
use normalize::{literal_breaks_with_images, push_escaped_image_fallback, push_escaped_markdown};
pub use panes::{
    STEP_DETACH_THRESHOLD, code, copy_button, diff_pane, follow_tool_pane, hold_frame,
    language_for_path, link_menu, search_code, steps_pane, tool_pane,
};
pub(crate) use panes::{code_body, code_viewport};
#[cfg(target_arch = "wasm32")]
pub use panes::{wake_on_web_renderer_load, web_renderers};
use search::prose_ranges_with_images;
pub use search::{
    ImageSearch, LiftedImage, prose_has_highlight_with_images, prose_has_match,
    prose_has_match_with_images, prose_lifted_images,
};
use segments::{slice_matches, split_deep_headings};
#[cfg(test)]
use style::codenomad_syntax_theme;
pub use style::{ProseAccent, with_prose_accent};
pub(crate) use style::{
    blockquote_frame, codenomad_markdown_style, heading_font_for_level, heading_margin_for_level,
    prose_style,
};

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

type ProseHighlights = (
    Vec<(Vec<std::ops::Range<usize>>, rune_kit::markdown::Highlight)>,
    Option<String>,
);

thread_local! {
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
        .code_frame(move |card, code| frame(fence_viewport(card, code.wrapped), code))
        .diff_frame(diff_frame)
        .quote_frame(blockquote_frame(dark))
        .build(kit)
}

// Kit owns the highlighted code and selection. Its internal horizontal
// scroller is private, so let it take its natural width inside our viewport.
fn fence_viewport(card: El, wrapped: bool) -> El {
    use rune_kit::ScrollBar;
    let viewport = rune::col().key("code-viewport").w_full();
    if wrapped {
        // A scroll_x parent measures its children at max-content width even
        // with w_full. Keep the same path while restoring the width constraint.
        crate::layout::plain_scroll_area(viewport.child(rune::col().w_full().child(card)))
    } else {
        viewport
            .scroll_x()
            .child(rune::col().min_w_frac(1.0).child(card))
            .scroll_bar_styled(crate::layout::scroll_bar_style().horizontal())
    }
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
                    rune::col()
                        .w_full()
                        .child(code_header(code))
                        .child(fence_viewport(body, code.wrapped))
                })
                .quote_frame(blockquote_frame(dark))
                .on_link_tx(move |state, href, tx| open(state, href, tx))
                .images(move |src| image(src))
                .diagram_renderer(|src, ctx| {
                    let style =
                        crate::document_reader::fit_diagram(ctx.style.clone(), ctx.available_width);
                    rune_kit::mermaid::render(src, &style)
                })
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
