use crate::{Space, TextRole, tokens};
use rune::El;
use rune_kit::{MarkdownStyle, syntax};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProseAccent {
    #[default]
    Assistant,
    User,
}

thread_local! {
    pub(super) static PROSE_ACCENT: std::cell::Cell<ProseAccent> =
        const { std::cell::Cell::new(ProseAccent::Assistant) };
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
pub(crate) fn codenomad_markdown_style(
    kit: &rune_kit::Kit,
    dark: bool,
    code_block_border: rune::Color,
    highlight: bool,
) -> Box<MarkdownStyle> {
    markdown_style_on(kit, dark, code_block_border, highlight, "surface-canvas")
}

fn markdown_style_on(
    kit: &rune_kit::Kit,
    dark: bool,
    code_block_border: rune::Color,
    highlight: bool,
    surface: &str,
) -> Box<MarkdownStyle> {
    let style = codenomad_markdown_headings(kit, dark);
    let style = codenomad_markdown_margins(style);
    let style = codenomad_markdown_code(style, dark, code_block_border);
    let style = codenomad_markdown_blocks(style, dark);
    codenomad_markdown_links(style, kit, dark, highlight, surface)
}

pub(crate) fn codenomad_syntax_theme(kit: &rune_kit::Kit, dark: bool) -> syntax::SyntaxTheme {
    super::highlight_cache::cached_syntax_theme(kit, dark)
}

/// Align prose body optical measure with Solid's Chromium 13px Segoe UI (~2.6% wider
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
    // 19px code block line-height matching Solid.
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
    // Outside list markers in primary ink (~36px indent, 4px gap) so ordered `1.` aligns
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
    surface: &str,
) -> Box<MarkdownStyle> {
    let t = tokens(dark);
    let bg = t.color(surface);
    let accent = t.color("accent-primary");
    let hover = t.color("accent-hover");
    let link = crate::layout::readable_on(bg, &[accent, hover, t.color("text-primary")]);
    let underline = if link == accent {
        rune::Color::TRANSPARENT
    } else {
        link
    };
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
            .link(link)
            .link_hover(crate::layout::readable_on(bg, &[hover, link]))
            .link_underline(underline)
            .task_checkbox(
                14.0,
                0.0,
                8.0,
                None,
                t.color("accent-primary"),
                crate::selection_controls::selection_mark_on(t.color("accent-primary")),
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
            .table_scroll_bar(t.color("scrollbar-thumb"), t.color("scrollbar-thumb-hover"))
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
    let accent = PROSE_ACCENT.with(std::cell::Cell::get);
    let surface = match accent {
        ProseAccent::Assistant => "message-assistant-bg",
        ProseAccent::User => "message-user-bg",
    };
    let style = markdown_style_on(kit, dark, rune::Color::TRANSPARENT, highlight, surface);
    // Thread messages match Solid's `* { margin: 0 }` on `<p>` so consecutive paragraphs in
    // one message advance by one line (~20 px) without a blank gap, leaving `codenomad_markdown_style`
    // (Markdown file preview) untouched.
    // Thread lists match Solid `.markdown-body ul, .markdown-body ol` (`padding-inline-start: 1.5rem`
    // = 24 px per level, ~23 px level 1 / ~46 px level 2), leaving `codenomad_markdown_style` untouched.
    // rune-kit's `table_frame` and `table_outline(Some(_))` hardcode `radius(6.0)`; clearing
    // the rounded outline via `table_outline(None)` keeps thread Markdown tables square (`0.0`)
    // with header fill and horizontal/vertical grid rules (upgrade to explicit `table_radius(0.0)`
    // if rune-kit adds one), leaving `codenomad_markdown_style` untouched.
    let style = Box::new(
        (*style)
            .paragraph_margin(0.0, 0.0)
            .list(24.0, 4.0)
            .table_outline(None),
    );
    match accent {
        ProseAccent::Assistant => style,
        ProseAccent::User => {
            let user = tokens(dark).color("message-user-border");
            Box::new((*style).strong_color(user).heading_color(user))
        }
    }
}
