use super::details::{self, DetailsState};
use crate::{Length, Space, kit, tokens};
use rune::{El, TextStyle};
use rune_kit::MarkdownStyle;
use rune_kit::markdown::{Block, CodeFrame, parse};

pub(super) fn markdown_style(dark: bool) -> Box<MarkdownStyle> {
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
    text: &str,
    viewport_width: Option<f32>,
    diagram_label: &'static str,
    details_label: &str,
    details_state: DetailsState,
    open: impl Fn(&mut S, &str, &mut rune::Tx) + 'static,
    menu: impl Fn(&mut S, &str, (f32, f32), &mut rune::Tx) + 'static,
    wrap: impl Fn((usize, usize), &str) -> bool + 'static,
    code_header: impl Fn(usize, &CodeFrame<'_>) -> El + 'static,
    image: impl Fn(&str) -> Option<rune::Image> + 'static,
) -> El {
    let dark = crate::layout::dark();
    let open = std::rc::Rc::new(open);
    let menu = std::rc::Rc::new(menu);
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
                menu.clone(),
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

pub fn code_header(language: &str, wrap: El, copy: El) -> El {
    let t = tokens(crate::layout::dark());
    let size = t.number("font-size-xs").px();
    let line = t.number("line-height-tight").px();
    let label_font = TextStyle::new(size, t.number("font-weight-semibold").px()).lh(size * line);
    rune::row()
        .w_full()
        .min_h(t.length(Length::IconButton).px())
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

pub fn code_wrap<S: 'static>(
    label: &str,
    active: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = crate::layout::dark();
    crate::icon_button::IconButton::toggle(&crate::icons::WRAP_TEXT, label, active)
        .profile(crate::icon_button::IconButtonProfile::RowInline)
        .activate_on_space(false)
        .on_press_tx(press)
        .build_for(dark)
}

pub fn code_copy<S: 'static>(label: &str, copy: impl Fn(&mut S, &mut rune::Tx) + 'static) -> El {
    crate::markdown::copy_button(label, copy)
}
