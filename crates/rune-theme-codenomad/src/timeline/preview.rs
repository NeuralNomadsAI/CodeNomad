//! Passive, bounded Markdown overlay, anchored outside the scrolling rail.
use crate::{
    Space,
    layout::{self, Layout},
    markdown::{self, ProseAccent},
    shell::popover::{
        PopoverBorder, PopoverElevation, PopoverTransition, anchor_surface, overlay_chrome,
    },
    tokens,
};
use rune::{El, ScrollSpec};
use rune_kit::Placement;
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
    #[cfg(test)]
    static EXCERPT_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

pub type HeaderIcon = &'static rune::Icon;

#[derive(Clone, Copy)]
pub struct Header<'a> {
    pub icon: HeaderIcon,
    pub title: &'a str,
    pub detail: Option<&'a str>,
    pub chip: Option<&'a str>,
}

fn header_row(header: Header<'_>, dark: bool) -> El {
    let t = tokens(dark);
    let mut row = rune::row()
        .w_full()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .child(
            rune::icon(header.icon, t.metric("timelineGlyph", "width").px())
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(crate::transcript::part_header_text(
            header.title,
            header.detail,
        ));
    if let Some(chip) = header.chip.map(str::trim).filter(|c| !c.is_empty()) {
        row = row.child(crate::tool_card::task_meta_chip(chip));
    }
    row
}

pub fn marker_hover(button: El) -> El {
    button.hover_delays(OPEN_DELAY, Duration::ZERO)
}

fn format_description(header: Option<Header<'_>>, body_label: &str) -> String {
    let mut parts = Vec::new();
    if let Some(h) = header {
        for piece in [Some(h.title), h.detail, h.chip].into_iter().flatten() {
            let trimmed = piece.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.to_owned());
            }
        }
    }
    if !body_label.is_empty() {
        parts.push(body_label.to_owned());
    }
    parts.join(" ")
}

pub fn description(header: Option<Header<'_>>, text: &str) -> String {
    let body_label = if text.trim().is_empty() {
        String::new()
    } else {
        prepared_excerpt(text).1
    };
    format_description(header, &body_label)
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
    let plain = markdown::plain_text(source, false);
    plain.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn surface(
    marker: &str,
    header: Option<Header<'_>>,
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
    let prepared = (!text.trim().is_empty()).then(|| prepared_excerpt(text));
    // Rune caps names inferred from descendants; use the full bounded rendered text.
    let label = format_description(header, prepared.as_ref().map_or("", |(_, l)| l.as_str()));
    let text_w = (w - 2.0 * t.space(Space::Md).px()).max(0.0);
    let content = prepared.map(|(source, _)| {
        let stamp = (source.as_str(), accent, text_w.to_bits());
        markdown::hold_frame(CONTENT_KEY.into(), stamp, || {
            markdown::with_prose_accent(accent, || markdown::preview_prose(&source, text_w))
        })
        .key(CONTENT_KEY)
    });
    let mut body = rune::col()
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
        .pad(Space::Md);
    if let Some(h) = header {
        body = body.gap(t.space(Space::Sm).px()).child(header_row(h, dark));
        if let Some(content) = content {
            body = body
                .child(crate::primitives::horizontal_divider())
                .child(content);
        }
    } else if let Some(content) = content {
        body = body.child(content);
    }
    // Width and maximum height follow timeline-preview.css.
    let surface = overlay_chrome(body.hover_scrollbar(), dark, PopoverBorder::Subtle, false);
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
        assert_eq!(description(None, "**Bold** line\nnext"), first.1);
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
                            None,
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

    #[test]
    fn surface_renders_header_card_preserving_markdown_punctuation() {
        let escaped_file = markdown::escape_inline("pkg/__init__.py", 4096);
        let cases = [
            (
                true,
                Header {
                    icon: super::super::tool_icon(Some("glob")),
                    title: "glob",
                    detail: Some("**/*.rs"),
                    chip: None,
                },
                "src/main.rs".to_owned(),
                "**/*.rs",
            ),
            (
                false,
                Header {
                    icon: super::super::tool_icon(Some("apply_patch")),
                    title: "apply_patch",
                    detail: Some("pkg/__init__.py"),
                    chip: None,
                },
                format!("- {escaped_file}\n\n```diff\n@@ -1 +1 @@\n+x\n```"),
                "apply_patch",
            ),
        ];
        for (dark, header, body, expected) in cases {
            let mut rt = rune::Runtime::new(
                (dark, header, body),
                |(dark, header, body), cx| {
                    layout::render_with_dark(cx, *dark, |_| {
                        rune::col()
                            .w(800.0)
                            .h(600.0)
                            .child(rune::el().key("anchor").w(20.0).h(20.0))
                            .children(surface(
                                "anchor",
                                Some(*header),
                                body,
                                ProseAccent::Assistant,
                                [800.0, 600.0],
                                |_| {},
                            ))
                    })
                },
                (800.0, 600.0),
                rune::Env::new(true, 1.0),
            );
            rt.frame(0.02);
            let elements = rt.elements();
            assert!(
                elements.iter().any(|el| el.path.contains(KEY)
                    && el.text.as_deref().is_some_and(|t| t.contains(expected))),
                "expected header to preserve {expected:?}"
            );
            if !dark {
                assert!(
                    elements.iter().any(|el| el.path.contains(CONTENT_KEY)
                        && el
                            .text
                            .as_deref()
                            .is_some_and(|t| t.contains("pkg/__init__.py"))),
                    "expected escaped path to keep underscores"
                );
            }
        }
    }
}
