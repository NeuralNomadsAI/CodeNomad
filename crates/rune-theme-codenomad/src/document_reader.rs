use crate::{Tokens, kit, layout::Layout, tokens};
use rune::{El, ScrollSpec, TextStyle};
pub use rune_kit::markdown::CodeFrame;

mod details;
pub mod editor;
#[cfg(test)]
mod image_tests;
mod markdown_view;
pub(crate) mod mermaid_limit;
#[cfg(test)]
mod mermaid_tests;
mod mermaid_view;
mod source_code;
mod toolbar;

pub use crate::generated_layout::DRAWER_GEOMETRY;
pub use details::DetailsState;
pub use markdown_view::{code_copy, code_header, code_wrap, markdown, markdown_image_sources};
pub(crate) use mermaid_view::{MERMAID_MAX_ITEMS, fit_diagram};
pub use mermaid_view::{
    MermaidFallback, mermaid, mermaid_fallback, mermaid_frame, streaming_mermaid,
};
pub use source_code::{
    SearchHighlights, hold_source, source, source_font, source_view, source_width,
    source_with_highlights,
};
pub use toolbar::{PAPERCLIP, attach_button, copy_button, search_bar, search_button, wrap_button};

pub fn surface() -> El {
    let dark = crate::layout::dark();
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
    label: &str,
    disabled: bool,
    active: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = crate::layout::dark();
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
pub fn rendered_viewport(content: El) -> El {
    focus_scroll(crate::layout::dark(), viewport(content, true))
}
pub fn html_preview_viewport(key: &'static str, label: &str) -> El {
    let t = tokens(crate::layout::dark());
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
