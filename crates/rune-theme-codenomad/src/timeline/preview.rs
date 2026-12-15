//! Passive, bounded Markdown overlay, anchored outside the scrolling rail.
use crate::{
    Space, kit,
    layout::{self, Layout},
    markdown::{self, ProseAccent},
    shell::popover::{
        PopoverBorder, PopoverElevation, PopoverTransition, anchor_surface, overlay_chrome,
    },
    tokens,
};
use pulldown_cmark::{Event, Options, Parser, TagEnd};
use rune::{El, ScrollSpec};
use rune_kit::{Markdown, MarkdownRenderers, MissingImage, Placement};
use std::{cell::RefCell, time::Duration};

pub const KEY: &str = "timeline-peek";
const CONTENT_KEY: &str = "timeline-peek-md";
pub const OPEN_DELAY: Duration = Duration::from_millis(200);

struct CachedExcerpt {
    raw: String,
    source: String,
    label: String,
}

thread_local! {
    static LAST_EXCERPT: RefCell<Option<CachedExcerpt>> = const { RefCell::new(None) };
    static PREVIEW_RENDERERS: MarkdownRenderers =
        MarkdownRenderers::new().with_diagram(|_, _| None);
    #[cfg(test)]
    static EXCERPT_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub fn marker_hover(button: El) -> El {
    button.hover_delays(OPEN_DELAY, Duration::ZERO)
}

pub fn description(text: &str) -> String {
    prepared_excerpt(text).1
}

fn prepared_excerpt(text: &str) -> (String, String) {
    LAST_EXCERPT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(cached) = slot.as_ref().filter(|entry| entry.raw == text) {
            return (cached.source.clone(), cached.label.clone());
        }
        #[cfg(test)]
        EXCERPT_BUILDS.with(|count| count.set(count.get() + 1));
        let source = markdown::literal_breaks(text).into_owned();
        let label = rendered_words(&source);
        *slot = Some(CachedExcerpt {
            raw: text.to_owned(),
            source: source.clone(),
            label: label.clone(),
        });
        (source, label)
    })
}

fn rendered_words(source: &str) -> String {
    let mut rendered = String::new();
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    for event in Parser::new_ext(source, options) {
        match event {
            Event::Text(text) | Event::Code(text) => rendered.push_str(&text),
            Event::SoftBreak
            | Event::HardBreak
            | Event::End(
                TagEnd::Paragraph
                | TagEnd::Heading(_)
                | TagEnd::Item
                | TagEnd::CodeBlock
                | TagEnd::TableCell
                | TagEnd::TableHead
                | TagEnd::TableRow,
            ) => rendered.push(' '),
            _ => {}
        }
    }
    rendered.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn surface(
    marker: &str,
    text: &str,
    accent: ProseAccent,
    [width, height]: [f32; 2],
    on_scroll: impl Fn(rune::ScrollPos) + 'static,
) -> Option<El> {
    let w = 360.0_f32.min(width - 32.0);
    let h = 420.0_f32.min(height - 32.0);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let dark = layout::dark();
    let t = tokens(dark);
    let k = &*kit(dark);
    // Rune caps names inferred from descendants; use the full bounded rendered text.
    let (source, label) = prepared_excerpt(text);
    let text_w = (w - 2.0 * t.space(Space::Md).px()).max(0.0);
    let style = (*markdown::with_prose_accent(accent, || markdown::prose_style(k, dark, false)))
        .text_width(text_w);
    let content = Markdown::new(source)
        .key(CONTENT_KEY)
        .style(style)
        .scroll_wide(true)
        .wrap_code(true)
        .wrap_anywhere(true)
        .renderers(PREVIEW_RENDERERS.with(Clone::clone))
        .images(|_| None)
        .missing_image(MissingImage::AltText)
        .quote_frame(markdown::blockquote_frame(dark))
        .tasks_read_only()
        .build(k);
    // Width and maximum height follow timeline-preview.css.
    let surface = overlay_chrome(
        rune::col()
            .key(KEY)
            .role("tooltip")
            .label(label)
            .w(w)
            .max_h(h)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .on_scroll_offset(on_scroll)
            .pad(Space::Md)
            .child(content)
            .hover_scrollbar(),
        dark,
        PopoverBorder::Subtle,
        false,
    );
    Some(anchor_surface(
        surface,
        marker,
        Placement::Left,
        t.space(Space::Xs).px(),
        None,
        PopoverElevation::Panel,
        PopoverTransition::None,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepared_excerpt_reuses_cached_active_entry_and_updates_on_change() {
        LAST_EXCERPT.with(|slot| *slot.borrow_mut() = None);
        let before = EXCERPT_BUILDS.with(std::cell::Cell::get);

        let first = prepared_excerpt("**Bold** line\nnext");
        assert_eq!(first.1, "Bold line next");
        assert_eq!(EXCERPT_BUILDS.with(std::cell::Cell::get), before + 1);

        let second = prepared_excerpt("**Bold** line\nnext");
        assert_eq!(second, first);
        assert_eq!(description("**Bold** line\nnext"), first.1);
        assert_eq!(EXCERPT_BUILDS.with(std::cell::Cell::get), before + 1);

        let updated = prepared_excerpt("# Heading");
        assert_eq!(updated.1, "Heading");
        assert_eq!(EXCERPT_BUILDS.with(std::cell::Cell::get), before + 2);
        LAST_EXCERPT.with(|slot| {
            assert_eq!(
                slot.borrow().as_ref().map(|entry| entry.raw.as_str()),
                Some("# Heading")
            );
        });
    }

    #[test]
    fn surface_renders_transcript_markdown_without_mermaid_diagrams() {
        let doc = concat!(
            "**Bold** text\n\n",
            "![Preview alt](https://example.invalid/pic.png)\n\n",
            "```mermaid\nflowchart TD\nA-->B\n```"
        );
        let mut rt = rune::Runtime::new(
            doc,
            |doc, cx| {
                layout::render_with_dark(cx, true, |_| {
                    rune::col()
                        .w(800.0)
                        .h(600.0)
                        .child(rune::el().key("anchor").w(20.0).h(20.0))
                        .children(surface(
                            "anchor",
                            doc,
                            ProseAccent::User,
                            [800.0, 600.0],
                            |_| {},
                        ))
                })
            },
            (800.0, 600.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.02);
        rt.frame(0.02);
        assert!(rt.find(KEY).is_some());
        assert!(rt.find(CONTENT_KEY).is_some());
        let elements = rt.elements();
        assert!(
            elements.iter().any(|el| el.path.contains(KEY)
                && el.text.as_deref().is_some_and(|t| t.contains("A-->B"))),
            "mermaid fence should fall back to code text inside the timeline preview"
        );
        assert!(
            elements.iter().any(|el| el.path.contains(KEY)
                && el
                    .text
                    .as_deref()
                    .is_some_and(|t| t.contains("Preview alt"))),
            "images should fall back to plain alt text inside the timeline preview"
        );
        assert!(
            !elements
                .iter()
                .any(|el| el.path.contains(KEY) && el.role == "figure"),
            "timeline preview must not mount rendered Mermaid diagrams"
        );
    }
}
