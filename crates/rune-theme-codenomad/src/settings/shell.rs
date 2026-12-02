use super::{card_title, icons};
use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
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
    let tokens = tokens(dark);
    let body = col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Sm)
        .children(target_label.map(|label| text(label).wrap().key("direct-recovery-target")))
        .children(fields)
        .children(error)
        .child(layout::action_row().children(actions));
    let kit = crate::kit(dark);
    let modal = col()
        .key("direct-recovery-dialog")
        .role("dialog")
        .label(title)
        .full_width()
        .max_w(460.0)
        .fill(tokens.color("surface-overlay"))
        .child(heading(title))
        .child(body);
    let modal = match on_dismiss {
        Some(dismiss) => modal.modal(true, dismiss).modal_click_outside(false),
        None => modal
            .modal(false, |_: &mut S| {})
            .modal_click_outside(false),
    };
    let dialog = kit.elevate(modal, &kit.elevation.overlay);
    el().key("direct-recovery-layer")
        .absolute(0.0, 0.0)
        .full_width()
        .full_height()
        .center()
        .fill(kit.c.scrim)
        .child(dialog)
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
    let theme = tokens(dark);
    let header = row()
        .full_width()
        .center_y()
        .h(theme.length(crate::Length::Chrome).px())
        .fill(theme.color("surface-chrome"))
        .px(theme.space(Space::Md).px())
        .border_sides([0.0, 0.0, 1.0, 0.0], theme.color("border-divider"))
        .child(
            text(title)
                .role("heading")
                .text_role(TextRole::Title)
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .child(close_button);
    let kit = crate::kit(dark);
    let mut dialog = kit.elevate(
        col()
            .key(key)
            .role("dialog")
            .label(title)
            .full_width()
            .min_h(0.0)
            .max_w(520.0)
            .fill(theme.color("surface-overlay"))
            .border(1.0, theme.color("border-base"))
            .child(header)
            .child(
                col()
                    .full_width()
                    .min_h(0.0)
                    .shrink()
                    .max_h(560.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .pad(Space::Md)
                    .separate(Space::Sm)
                    .child(body),
            )
            .modal_tx(true, dismiss)
            .modal_click_outside(false),
        &kit.elevation.overlay,
    );
    if let Some(target) = focus_return {
        dialog = dialog.focus_return(target);
    }
    el().key(format!("{key}-layer"))
        .absolute(0.0, 0.0)
        .full_width()
        .full_height()
        .pad(Space::Sm)
        .center()
        .fill(kit.c.scrim)
        .child(dialog)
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
            row()
                .full_width()
                .center_y()
                .pad(Space::Sm)
                .child(
                    text(title)
                        .text_role(TextRole::Title)
                        .role("heading")
                        .grow(1.0),
                )
                .child(close_button),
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
                .child(body),
        )
        .modal(true, close)
        .modal_click_outside(false)
}

pub fn log_block(content: &str) -> El {
    let t = tokens(layout::dark());
    col()
        .full_width()
        .pad(Space::Sm)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-divider"))
        .child(
            text(content)
                .text_role(TextRole::Mono)
                .literal_direction()
                .wrap()
                .selectable(true),
        )
}

#[cfg(not(target_arch = "wasm32"))]
pub fn placed_window<S: 'static>(
    spec: rune::WindowSpec<S>,
    position: (i32, i32),
    dimensions: (u32, u32),
    maximized: bool,
) -> rune::WindowSpec<S> {
    spec.options(rune::WindowOptions {
        position: Some(position),
        physical_size: Some(dimensions),
        ..Default::default()
    })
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
                .children(children),
        )
}

pub fn render<S, T>(
    cx: &mut Cx<S>,
    dark: bool,
    palette: Option<crate::palettes::ResolvedPalette>,
    build: impl FnOnce(&mut Cx<S>) -> T,
) -> T {
    crate::palettes::with_resolved(palette, || layout::render_with_dark(cx, dark, build))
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
    row()
        .full_width()
        .center_y()
        .h(h)
        .fill(t.color("surface-chrome"))
        .px(t.space(Space::Md).px())
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(
            text(title)
                .role("heading")
                .font(title_style)
                .color(t.color("text-primary")),
        )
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
                .children(children),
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
    let t = tokens(layout::dark());
    let glyph = match icon_key {
        "shield-check" => &icons::SHIELD_CHECK,
        "monitor-up" => &icons::MONITOR_UP,
        "server" => &icons::SERVER,
        _ => &icons::INFO,
    };
    row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .separate(Space::Sm)
        .child(
            rune::icon(glyph, 16.0)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(card_title(title))
}
