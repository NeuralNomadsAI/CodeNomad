use super::highlight_cache::cached_syntax_spans;
use crate::{Space, TextRole, layout::dark, tokens};
use rune::{El, ScrollSpec};
use rune_kit::syntax;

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

pub fn language_for_path(path: &str) -> &str {
    syntax::lang_for_path(path).unwrap_or("text")
}

pub fn copy_button<S: 'static>(label: &str, copy: impl Fn(&mut S, &mut rune::Tx) + 'static) -> El {
    crate::icon_button::IconButton::action(&crate::icons::COPY, label)
        .profile(crate::icon_button::IconButtonProfile::RowInline)
        .activate_on_space(false)
        .build_copy(dark(), copy)
}

pub fn hold_frame(key: String, stamp: impl std::hash::Hash, build: impl FnOnce() -> El) -> El {
    #[cfg(target_arch = "wasm32")]
    let stamp = (web_renderers(), stamp);
    rune::memo(key, (crate::layout::appearance_key(), stamp), build)
}

#[cfg(target_arch = "wasm32")]
pub fn wake_on_web_renderer_load(wake: rune::Waker) {
    let lexer = wake.clone();
    syntax::set_web_waker(move || lexer());
    rune_kit::mermaid::set_web_waker(move || wake());
}

#[cfg(target_arch = "wasm32")]
pub fn web_renderers() -> (u64, u64) {
    (
        syntax::web_ready_generation(),
        rune_kit::mermaid::web_ready_generation(),
    )
}

pub fn tool_pane(content: El, large: bool) -> El {
    follow_tool_pane(content, large, false)
}

/// A `tool_pane` whose viewport follows its content's bottom: it mounts pinned, keeps the
/// newest streamed text in view while the reader stays at the bottom, detaches when the
/// reader scrolls up and re-attaches when they return to the end. Callers key the pane so
/// the reading position survives rebuilds.
pub fn following_tool_pane(content: El, large: bool) -> El {
    follow_tool_pane(content, large, true)
}

fn follow_tool_pane(content: El, large: bool, stick_bottom: bool) -> El {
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
        cached_syntax_spans(dark, language, source)
    } else {
        Vec::new()
    };
    use crate::{
        card::{Card, CardBorder, CardPadding},
        timeline::search,
    };
    let kit = crate::kit(dark);
    let font = tokens(dark).text(TextRole::Mono);
    let mut view = rune_kit::code_editor::CodeView::new(source)
        .plain()
        .style(font)
        .padding(0.0, 0.0)
        .line_numbers(false)
        .wrap(wrap)
        .internal_scroll(!wrap)
        .scroll_bar_styled(crate::layout::scroll_bar_style())
        .selectable(true)
        .by_line(true)
        .spans(spans);
    if wrap {
        // Only the text leaf wraps. An unbounded gutter hint avoids a
        // shared width observer across differently sized transcript rows.
        view = view.wrap_width(Some(f32::MAX)).wrap_anywhere(true);
    }
    if let Some(query) = query {
        view = view.text_highlights(search::highlights(source, query));
    }
    let viewport = view.build(&kit);
    Card::inset()
        .frame_border(CardBorder::None)
        .pad_style(CardPadding::Compact)
        .no_gap()
        .child(viewport)
        .build_for(dark)
}

pub(crate) fn code_body(body: El, wrap: bool) -> El {
    use crate::card::{Card, CardBorder, CardPadding};
    Card::inset()
        .frame_border(CardBorder::None)
        .pad_style(CardPadding::Compact)
        .no_gap()
        .child(code_viewport(
            body,
            wrap,
            tokens(dark()).text(TextRole::Mono),
        ))
        .build()
}

pub(crate) fn code_viewport(body: El, wrap: bool, font: rune::TextStyle) -> El {
    use crate::layout::Layout;
    let kit = crate::kit(dark());
    let body = body
        .font(font)
        .color(kit.c.text_base)
        .by_line()
        .selectable(true)
        .selection_color(kit.selection())
        .literal_direction();
    let viewport = if wrap {
        rune::col()
            .full_width()
            .child(body.full_width().wrap_anywhere())
    } else {
        rune_kit::ScrollBar::scroll_bar_styled(
            rune::col()
                .full_width()
                .literal_direction()
                .scroll_x()
                .child(body),
            crate::layout::scroll_bar_style().horizontal(),
        )
    };
    viewport.literal_direction()
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
