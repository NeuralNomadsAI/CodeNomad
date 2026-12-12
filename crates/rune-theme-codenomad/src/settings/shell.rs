use super::{card_title_with_icon, icons};
use crate::{
    Space, TextRole,
    card::{Card, CardBorder, CardPadding},
    layout::{self, Layout},
    tokens,
    window_frame::{HeaderSurface, UtilityHeader, WindowFrame, centered_backdrop},
};
use rune::{AppSpec, Cx, El, ScrollSpec, col, el, row, text};

pub(crate) fn settings_kit(dark: bool) -> rune_kit::Kit {
    let mut kit = crate::kit(dark).clone();
    if legacy_scale() {
        kit.ty.ui = rune::TextStyle::new(14.0, 400.0).lh(20.0);
        kit.ty.ui_medium = rune::TextStyle::new(14.0, 500.0).lh(20.0);
        kit.ty.ui_compact = rune::TextStyle::new(14.0, 400.0).lh(20.0);
    } else {
        kit.ty.ui = rune::TextStyle::new(13.0, 400.0).lh(18.0);
        kit.ty.ui_medium = rune::TextStyle::new(13.0, 500.0).lh(18.0);
        kit.ty.ui_compact = rune::TextStyle::new(12.0, 400.0).lh(17.0);
    }
    kit
}

pub const WINDOW_SIZE: (f32, f32) = (1100.0, 760.0);
pub const WINDOW_MIN: (f32, f32) = (760.0, 560.0);
pub const NARROW_BREAKPOINT: f32 = 600.0;
pub const STACK_BREAKPOINT: f32 = 640.0;
const SIDEBAR_WIDTH: f32 = 260.0;
const PANE_STACK_BREAKPOINT: f32 = 500.0;

thread_local! {
    static STACKED_CONTROLS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static LEGACY_SCALE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn is_narrow(viewport_width: f32) -> bool {
    viewport_width > 0.0 && viewport_width < NARROW_BREAKPOINT
}

pub fn is_legacy_stacked(viewport_width: f32) -> bool {
    viewport_width > 0.0 && viewport_width <= STACK_BREAKPOINT
}

pub fn is_stacked(viewport_width: f32) -> bool {
    if viewport_width <= 0.0 {
        return false;
    }
    if viewport_width <= STACK_BREAKPOINT {
        return true;
    }
    // With the desktop sidebar visible, stack controls when the remaining pane width cannot hold
    // labels, wide selectors, and inline actions side by side without overflow (BA78).
    !is_narrow(viewport_width) && (viewport_width - SIDEBAR_WIDTH) <= PANE_STACK_BREAKPOINT
}

pub fn stacked_controls() -> bool {
    STACKED_CONTROLS.with(std::cell::Cell::get)
}

pub(super) fn legacy_scale() -> bool {
    LEGACY_SCALE.with(std::cell::Cell::get)
}

/// Runs `f` with the pre-BA86 Settings dimensions and typography so protected sections
/// (`BA84` SideCars) remain visually unchanged while sharing chrome helpers.
pub fn with_legacy_scale<R>(f: impl FnOnce() -> R) -> R {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            LEGACY_SCALE.with(|cell| cell.set(self.0));
        }
    }
    let previous = LEGACY_SCALE.with(|cell| cell.replace(true));
    let _reset = Reset(previous);
    f()
}

pub fn with_stacked<R>(stacked: bool, f: impl FnOnce() -> R) -> R {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            STACKED_CONTROLS.with(|cell| cell.set(self.0));
        }
    }
    let previous = STACKED_CONTROLS.with(|cell| cell.replace(stacked));
    let _reset = Reset(previous);
    f()
}

pub fn spec<S: 'static>(
    title: &'static str,
    init: fn() -> S,
    view: fn(&S, &mut Cx<S>) -> El,
) -> AppSpec<S> {
    AppSpec {
        min_size: Some(WINDOW_MIN),
        families: layout::font_families(),
        ..AppSpec::new(title, WINDOW_SIZE, init, view)
    }
}

pub fn save_warning_spec<S: 'static>(
    title: &'static str,
    init: fn() -> S,
    view: fn(&S, &mut Cx<S>) -> El,
) -> AppSpec<S> {
    AppSpec {
        families: layout::font_families(),
        ..AppSpec::new(title, (460.0, 150.0), init, view)
    }
}

pub fn authentication_dialog<S: 'static>(
    title: &str,
    fields: impl IntoIterator<Item = El>,
    error: Option<El>,
    actions: impl IntoIterator<Item = El>,
) -> El {
    authentication_dialog_with_dismiss(title, None, fields, error, actions, None::<fn(&mut S)>)
}

pub fn authentication_dialog_with_dismiss<S: 'static>(
    title: &str,
    target_label: Option<&str>,
    fields: impl IntoIterator<Item = El>,
    error: Option<El>,
    actions: impl IntoIterator<Item = El>,
    on_dismiss: Option<impl Fn(&mut S) + 'static>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let (vw, vh) = crate::theme_context::window_size();
    let width = crate::window_frame::clamped_modal_width(vw, 460.0, 1280.0);
    let inset = t.space(Space::Md).px();
    let (title_style, header_h) = if legacy_scale() {
        (
            rune::TextStyle::new(16.0, t.number("font-weight-semibold").px()).lh(22.0),
            44.0,
        )
    } else {
        (
            rune::TextStyle::new(
                t.number("font-size-base").px(),
                t.number("font-weight-semibold").px(),
            )
            .lh(18.0),
            40.0,
        )
    };
    let max_body_h = if vh > 0.0 {
        (vh - inset * 2.0 - header_h - 2.0).max(160.0)
    } else {
        560.0
    };
    let on_dismiss = on_dismiss.map(std::rc::Rc::new);
    let mut header = UtilityHeader::new(title)
        .surface(HeaderSurface::Chrome)
        .height_px(header_h)
        .title_style(title_style);
    if let Some(dismiss) = on_dismiss.clone() {
        let locale = crate::catalogue::render_locale(|| "en");
        let close_label = crate::catalogue::message(locale, "settings.providers.actions.close")
            .unwrap_or("Close");
        header = header.close_button(
            crate::window_control::CloseKind::Window,
            close_label,
            Some("direct-recovery-close"),
            move |s: &mut S, _| dismiss(s),
        );
    }
    let body = col()
        .full_width()
        .min_h(0.0)
        .shrink()
        .max_h(max_body_h)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .pad(Space::Md)
        .separate(Space::Sm)
        .children(target_label.map(|label| text(label).wrap().key("direct-recovery-target")))
        .children(fields)
        .children(error)
        .child(crate::button::modal_footer(actions))
        .hover_scrollbar();
    let modal = WindowFrame::new(title)
        .key("direct-recovery-dialog")
        .width_px(width)
        .min_height_px(0.0)
        .header(header.build_for(dark))
        .child(body)
        .build_surface_for(dark);
    let modal = match on_dismiss {
        Some(dismiss) => modal
            .modal(true, move |s: &mut S| dismiss(s))
            .modal_click_outside(false),
        None => modal
            .modal(false, |_: &mut S| {})
            .modal_click_outside(false),
    };
    let kit = crate::kit(dark);
    let dialog = kit.elevate(modal, &kit.elevation.overlay);
    centered_backdrop("direct-recovery-layer", dialog)
}

pub fn modal_dialog<S: 'static>(
    key: &str,
    title: &str,
    close_button: El,
    body: El,
    focus_return: Option<&str>,
    dismiss: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let (vw, vh) = crate::theme_context::window_size();
    let modal_width = crate::window_frame::clamped_modal_width(vw, 520.0, 1100.0);
    let inset = t.space(Space::Md).px();
    let chrome_h = t.length(crate::Length::Chrome).px();
    let max_body_h = if vh > 0.0 {
        (vh - inset * 2.0 - chrome_h - 2.0).clamp(160.0, 560.0)
    } else {
        480.0
    };
    let header = UtilityHeader::new(title)
        .surface(HeaderSurface::Chrome)
        .chrome_height()
        .close_control(close_button)
        .build_for(dark);
    let scroll_body = col()
        .full_width()
        .min_h(0.0)
        .shrink()
        .max_h(max_body_h)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .pad(Space::Md)
        .separate(Space::Sm)
        .child(body);
    let kit = crate::kit(dark);
    let mut dialog = kit.elevate(
        WindowFrame::new(title)
            .key(key)
            .min_height_px(0.0)
            .max_width_px(modal_width)
            .header(header)
            .child(scroll_body.hover_scrollbar())
            .build_surface_for(dark)
            .modal_tx(true, dismiss)
            .modal_click_outside(false),
        &kit.elevation.overlay,
    );
    if let Some(target) = focus_return {
        dialog = dialog.focus_return(target);
    }
    centered_backdrop(format!("{key}-layer"), dialog)
}

pub fn embedded_section<S: 'static>(
    title: &str,
    body: El,
    close_button: El,
    close: impl Fn(&mut S) + 'static,
) -> El {
    let tokens = tokens(layout::dark());
    col()
        .key("embedded-preferences")
        .absolute(0.0, 0.0)
        .full_width()
        .full_height()
        .fill(tokens.color("surface-overlay"))
        .role("dialog")
        .label(title)
        .child(
            UtilityHeader::new(title)
                .surface(HeaderSurface::Plain)
                .pad_uniform(Space::Sm)
                .close_control(close_button)
                .build(),
        )
        .child(
            col()
                .key("embedded-preferences-content")
                .full_width()
                .remaining()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .pad(Space::Md)
                .child(body)
                .hover_scrollbar(),
        )
        .modal(true, close)
        .modal_click_outside(false)
}

pub fn log_block(content: &str) -> El {
    Card::inset()
        .frame_border(CardBorder::Divider)
        .pad_style(CardPadding::Compact)
        .no_gap()
        .child(
            text(content)
                .text_role(TextRole::Mono)
                .literal_direction()
                .wrap()
                .selectable(true),
        )
        .build()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn placed_window<S: 'static>(
    spec: rune::WindowSpec<S>,
    position: (i32, i32),
    dimensions: (u32, u32),
    maximized: bool,
) -> rune::WindowSpec<S> {
    spec.options(
        rune::WindowOptions::default()
            .position(position)
            .physical_size(dimensions),
    )
    .map_app(|app| app.maximized(maximized))
}

pub fn narrow_frame(content: El, overlays: Vec<El>) -> El {
    let t = tokens(layout::dark());
    el().full_width()
        .full_height()
        .min_w(0.0)
        .fill(t.color("surface-secondary"))
        .child(content)
        .children(overlays)
}

pub fn embedded_narrow_frame<S: 'static>(
    title: &str,
    content: El,
    overlays: Vec<El>,
    on_escape: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    narrow_frame(content, overlays)
        .key("embedded-preferences")
        .absolute(0.0, 0.0)
        .role("dialog")
        .label(title)
        .modal_tx(true, on_escape)
        .modal_click_outside(false)
}

pub fn narrow_pane(section: &str, header: El, children: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    col()
        .full_width()
        .full_height()
        .min_w(0.0)
        .child(header)
        .child(
            col()
                .key(section)
                .full_width()
                .min_w(0.0)
                .remaining()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .px(t.space(Space::Md).px())
                .py(t.space(Space::Md).px())
                .children(children)
                .hover_scrollbar(),
        )
}

pub fn render<S, T>(
    cx: &mut Cx<S>,
    dark: bool,
    palette: Option<crate::palettes::ResolvedPalette>,
    build: impl FnOnce(&mut Cx<S>) -> T,
) -> T {
    crate::theme_context::render_with_scope(cx, dark, palette, build)
}

pub fn frame(sidebar: El, body: El, overlays: Vec<El>) -> El {
    let t = tokens(layout::dark());
    el().full_width()
        .full_height()
        .fill(t.color("surface-secondary"))
        .child(
            row()
                .full_width()
                .full_height()
                .child(
                    col()
                        .w(260.0)
                        .full_height()
                        .border_sides([0.0, 1.0, 0.0, 0.0], t.color("border-divider"))
                        .child(sidebar),
                )
                .child(body),
        )
        .children(overlays)
}

pub fn heading(title: &str) -> El {
    let t = tokens(layout::dark());
    let (title_style, h) = if legacy_scale() {
        (
            rune::TextStyle::new(16.0, t.number("font-weight-semibold").px()).lh(22.0),
            44.0,
        )
    } else {
        (
            rune::TextStyle::new(
                t.number("font-size-base").px(),
                t.number("font-weight-semibold").px(),
            )
            .lh(18.0),
            40.0,
        )
    };
    UtilityHeader::new(title)
        .surface(HeaderSurface::Chrome)
        .height_px(h)
        .title_style(title_style)
        .build()
}

pub fn pane(section: &str, title: &str, children: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .full_height()
        .child(heading(title))
        .child(
            col()
                .key(section)
                .full_width()
                .min_w(0.0)
                .remaining()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .px(t.space(Space::Lg).px())
                .py(t.space(Space::Md).px())
                .children(children)
                .hover_scrollbar(),
        )
}

#[cfg(target_os = "windows")]
pub fn with_caption(caption: El, frame: El) -> El {
    col()
        .full_width()
        .full_height()
        .child(caption)
        .child(el().full_width().remaining().child(frame))
}

pub fn heading_with_icon(icon_key: &str, title: &str) -> El {
    let glyph = match icon_key {
        "shield-check" => &icons::SHIELD_CHECK,
        "monitor-up" => &icons::MONITOR_UP,
        "server" => &icons::SERVER,
        "network" => &icons::NETWORK,
        _ => &icons::INFO,
    };
    card_title_with_icon(title, glyph)
}
