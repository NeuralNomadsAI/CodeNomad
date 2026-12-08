//! Geometry shared by the application bar and conversation panels.
pub mod blank_cleanup;
pub mod command_palette;
pub mod dialogs;
mod header_tabs;
pub mod icons;
mod menu_bar;
pub mod new_instance_launcher;
pub mod notices;
mod popup_fallback;
pub mod tab_rename;
pub mod temporary_close;
mod titlebar_menu;
pub use menu_bar::{MenuBar, MenuBarPick};
pub mod transcript_filters;
use crate::{
    Length, Space, TextRole, kit,
    layout::{self, Layout, enter_action},
    tokens,
};
pub use header_tabs::{
    ContextMeterDensity, PanelTabsInteraction, RIGHT_PANEL_TABS_SCROLL_KEY, connection_indicator,
    context_meter, panel_tabs, panel_tabs_in_direction, panel_tabs_interactive, right_panel_header,
};
pub use popup_fallback::{PopupMenuRequest, popup_fallback};
use rune::{App, AppSpec, Cx, El, Icon, Tx, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, ControlSize, IconButton, IconButtonVariant, SidebarRow, WindowTitlebar,
};
use std::rc::Rc;
pub use titlebar_menu::{
    TitlebarMenuEntry, focused_titlebar_editor, titlebar_menu_button, titlebar_menu_popover,
};

// Shell layout breakpoints; `assets/theme.json` (`layout`) copies the right drawer's for fixtures.
pub const CENTER_MIN: f32 = 390.0;
pub const PANEL_MIN: [f32; 2] = [220.0, 200.0];
pub const PANEL_DEFAULT: [f32; 2] = [340.0, 260.0];
pub fn default_right_panel(window_width: f32) -> f32 {
    (window_width * 0.35).max(PANEL_MIN[1])
}

pub enum Resize {
    Start,
    Set(f32),
    Nudge(f32),
    End,
}

pub fn panel_grip<S: 'static>(
    key: &str,
    label: &str,
    leading: bool,
    rtl: bool,
    held: bool,
    desired: f32,
    min: f32,
    max: f32,
    resize: impl Fn(&mut S, Resize, &mut Tx) + Clone + 'static,
) -> El {
    let t = tokens(layout::dark());
    let zero = Some(0.0);
    let width = t.space(Space::Xs).px();
    let accent = t.color("accent-primary");
    let drag_resize = resize.clone();
    let sign = if leading != rtl { 1.0 } else { -1.0 };
    let step = t.space(Space::Sm).px();
    el().key(key)
        .w(width)
        .pin(
            (!leading).then_some(0.0),
            zero,
            leading.then_some(0.0),
            zero,
        )
        .role("separator")
        .label(label)
        .range_value(f64::from(desired), f64::from(min), f64::from(max))
        .focusable(true)
        .fill(if held {
            accent
        } else {
            rune::Color::TRANSPARENT
        })
        .hover(accent)
        .cursor(rune::Cursor::ResizeColumn)
        .touch_drags_at_once()
        .on_drag(move |s, drag, tx| {
            let event = match drag.phase {
                rune::Phase::Down => {
                    drag.data = desired;
                    Resize::Start
                }
                rune::Phase::Move => Resize::Set(drag.data + sign * drag.dx),
                rune::Phase::Up => Resize::End,
            };
            drag_resize(s, event, tx);
        })
        .on_key(move |s, event, tx| {
            if event.mods != rune::Mods::default() {
                return false;
            }
            let delta = match event.key {
                rune::Key::Left => -step,
                rune::Key::Right => step,
                _ => return false,
            };
            resize(s, Resize::Nudge(desired + delta * sign), tx);
            true
        })
}

fn titlebar_height() -> f32 {
    tokens(layout::dark()).length(Length::Chrome).px()
}

/// A desktop window application configured by the theme layer.
pub type WindowApp<S> = rune::App<S>;
/// A producer can update an owning window independently of its next paint.
pub type WindowFeed<S> = rune::AppHandle<S>;
pub use rune::CloseResponse;

pub const MIN_UI_ZOOM: f32 = 0.5;
pub const MAX_UI_ZOOM: f32 = 2.0;
pub const UI_ZOOM_STEP: f32 = 0.1;

pub fn clamp_zoom(zoom: f32) -> f32 {
    if zoom.is_finite() {
        ((zoom * 10.0).round() / 10.0).clamp(MIN_UI_ZOOM, MAX_UI_ZOOM)
    } else {
        1.0
    }
}

pub fn apply_zoom<S>(cx: &mut Cx<S>, zoom: f32) {
    cx.zoom(clamp_zoom(zoom));
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SavedWindowPlacement {
    pub position: (i32, i32),
    pub content_size: (u32, u32),
    pub dpi_ratio: f64,
    pub maximized: bool,
    pub display: Option<((i32, i32), (u32, u32))>,
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CapturedWindowPlacement {
    pub position: (i32, i32),
    pub content_size: (u32, u32),
    pub dpi_ratio: f64,
    pub maximized: bool,
    pub full_screen: bool,
    pub minimized_without_restore: bool,
    pub display: Option<((i32, i32), (u32, u32))>,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn capture_window_placement(window: &rune::WindowHandle) -> Option<CapturedWindowPlacement> {
    Some(captured_window_placement(window.placement()?))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn captured_window_placement(p: rune::WindowPlacement) -> CapturedWindowPlacement {
    let (position, content_size) = p.restore.unwrap_or((p.position, p.content_size));
    CapturedWindowPlacement {
        position,
        content_size,
        dpi_ratio: p.scale,
        maximized: p.maximized,
        full_screen: p.full_screen,
        minimized_without_restore: p.minimized && p.restore.is_none(),
        display: p.display,
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn placed_app<S: 'static>(app: App<S>, saved: SavedWindowPlacement) -> App<S> {
    app.window_placement(rune::WindowPlacement {
        position: saved.position,
        content_size: saved.content_size,
        scale: saved.dpi_ratio,
        maximized: saved.maximized,
        display: saved.display,
        ..Default::default()
    })
}

pub fn app<S: 'static>(
    spec: AppSpec<S>,
    close_request: fn(&mut S, &mut Tx) -> CloseResponse,
    closing: fn(&mut S, &mut Tx),
    native_chrome: bool,
    locale: &'static str,
) -> App<S> {
    let mut app = App::new(spec)
        .on_close_request(close_request)
        .on_close(closing)
        .on_quit(closing);
    if let Some(mode) = text_smoothing() {
        app = app.font_smoothing(mode);
    }
    if native_chrome {
        native_locale(locale);
        app = app.titlebar(rune::Titlebar::new(titlebar_height()));
    }
    app
}

/// The glyph smoothing CodeNomad's windows draw with, where it differs from Rune's default. The
/// web app draws its text with `-webkit-font-smoothing: antialiased`, which Rune's `Off`
/// reproduces; Rune's macOS default (`On`) grows glyph outlines and reads bolder and brighter.
pub fn text_smoothing() -> Option<rune::FontSmoothing> {
    (rune::FontSmoothing::default() == rune::FontSmoothing::On).then_some(rune::FontSmoothing::Off)
}

/// Standard OS titlebar chrome for secondary windows that do not render their own titlebar,
/// keeping macOS traffic lights above the content view instead of overlapping top-left controls.
pub fn secondary_chrome() -> rune::Chrome {
    rune::Chrome {
        full_size_content: false,
        ..rune::Chrome::DEFAULT
    }
}

/// A separate window drawing its text as the app's main window does, with standard OS chrome.
pub fn window<S: 'static>(spec: rune::WindowSpec<S>) -> rune::WindowSpec<S> {
    let spec = spec.chrome(secondary_chrome());
    match text_smoothing() {
        Some(mode) => spec.font_smoothing(mode),
        None => spec,
    }
}

/// A shared secondary window drawing its text as the app's main window does, with standard OS chrome.
pub fn shared_window<S: 'static>(spec: rune::SharedWindowSpec<S>) -> rune::SharedWindowSpec<S> {
    let spec = spec.chrome(secondary_chrome());
    match text_smoothing() {
        Some(mode) => spec.font_smoothing(mode),
        None => spec,
    }
}

pub fn native_locale(locale: &'static str) {
    rune::labels::set_locale(locale);
    rune::labels::set_direction(if crate::catalogue::direction(locale) == "rtl" {
        rune::Direction::Rtl
    } else {
        rune::Direction::Ltr
    });
    rune::labels::set_labels(move |label| native_label(locale, label).map(str::to_owned));
}

fn native_label(locale: &str, label: rune::labels::Label<'_>) -> Option<&'static str> {
    use rune::labels::Label;
    crate::catalogue::message(
        locale,
        match label {
            Label::Cut => "window.menu.native.cut",
            Label::Copy => "window.menu.native.copy",
            Label::Paste => "window.menu.native.paste",
            Label::SelectAll => "window.menu.native.selectAll",
            Label::Undo => "window.menu.native.undo",
            Label::Redo => "window.menu.native.redo",
            Label::Minimize => "window.controls.minimize",
            Label::Maximize | Label::Restore => "window.controls.maximize",
            Label::Close => "window.controls.close",
            // macOS menu bar titles, AppKit's own Edit and Window included.
            Label::Menu("File") => "window.menu.file",
            Label::Menu("Edit") => "window.menu.edit",
            Label::Menu("View") => "window.menu.view",
            Label::Menu("Window") => "window.menu.window",
            Label::Menu("Help") => "window.menu.help",
            _ => return None,
        },
    )
}

#[test]
fn caption_labels_match_solid_in_every_locale() {
    use rune::labels::Label;
    let locales = crate::catalogue::SUPPORTED_LOCALES;
    assert_eq!(locales.len(), 10);
    for locale in locales {
        for (label, suffix) in [
            (Label::Minimize, "minimize"),
            (Label::Maximize, "maximize"),
            (Label::Restore, "maximize"),
            (Label::Close, "close"),
        ] {
            let key = format!("window.controls.{suffix}");
            let expected = crate::catalogue::message(locale, &key).unwrap();
            assert_eq!(
                native_label(locale, label),
                Some(expected),
                "{locale} {key}"
            );
            if *locale != "en" {
                assert_ne!(Some(expected), crate::catalogue::message("en", &key));
            }
        }
    }
    assert_eq!(
        native_label("fr", Label::Maximize),
        Some("Agrandir ou restaurer la fenêtre")
    );
    for locale in locales {
        for (name, key) in [
            ("File", "window.menu.file"),
            ("Edit", "window.menu.edit"),
            ("View", "window.menu.view"),
            ("Window", "window.menu.window"),
            ("Help", "window.menu.help"),
        ] {
            assert_eq!(
                native_label(locale, Label::Menu(name)),
                crate::catalogue::message(locale, key),
                "{locale} {key}"
            );
        }
    }
}

pub fn live_caption() -> bool {
    cfg!(target_os = "windows") && !rune::is_headless()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn is_headless() -> bool {
    rune::is_headless()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn application_quitting() -> bool {
    rune::quitting()
}

pub fn titlebar<S>(cx: &mut Cx<S>, title: &str, rtl: bool, menus: El) -> El {
    let t = tokens(layout::dark());
    let gutter = t.space(Space::Md).px();
    let mut insets = cx.chrome_insets();
    if cfg!(target_os = "windows") {
        let buttons = insets.leading + insets.trailing;
        // A locale switch can arrive after the host measured the previous direction.
        (insets.leading, insets.trailing) = if rtl { (buttons, 0.0) } else { (0.0, buttons) };
    }
    cx.caption_color(t.color("text-primary"));
    let mut bar = WindowTitlebar::from_insets(insets)
        .key("native-titlebar")
        .height(titlebar_height())
        .leading_padding(gutter)
        .trailing_padding(gutter)
        .gap(t.space(Space::Sm).px())
        .direction(if rtl {
            rune::Direction::Rtl
        } else {
            rune::Direction::Ltr
        })
        .fill(t.color("surface-shade-strong"));
    if cfg!(any(target_os = "windows", target_os = "linux")) {
        let logo = crate::empty_state::brand_logo_icon(16.0).key("titlebar-app-logo");
        bar = bar.leading(
            row()
                .center_y()
                .gap(t.space(Space::Sm).px())
                .child(logo)
                .child(menus),
        );
    } else {
        bar = bar
            .leading(
                text(title)
                    .key("app-title")
                    .font(t.text(TextRole::Small))
                    .color(t.color("text-secondary"))
                    .truncate(),
            )
            .leading(menus);
    }
    bar.build(&kit(layout::dark()))
}

pub fn titlebar_menu<S: 'static>(label: &str, activate: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    let activate = Rc::new(activate);
    let press = activate.clone();
    Button::new(label)
        .variant(ButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .on_press_tx(move |s, tx| press(s, tx))
        .build(&kit(layout::dark()))
        .preserve_focus_on_press(true)
        .on_key(enter_action(activate))
}

pub fn open_titlebar_menu<S: 'static>(
    tx: &mut Tx,
    anchor: &str,
    look: crate::layout::PopupMenuLook,
    items: impl IntoIterator<Item = (&'static str, &'static str, bool, bool)>,
    pick: impl FnOnce(&mut S, Option<&str>, &mut Tx) + 'static,
) {
    #[cfg(target_os = "windows")]
    tx.popup_menu(
        rune::PopupMenu::new()
            .style(look.into_style())
            .items(items.into_iter().map(|(id, name, enabled, checked)| {
                rune::PopupItem::new(id, name)
                    .enabled(enabled)
                    .checked(checked)
            })),
        anchor,
        pick,
    );
    #[cfg(not(target_os = "windows"))]
    let _ = (tx, anchor, look, items, pick);
}

pub fn frame() -> El {
    col().w_full().h_full().min_w(0.0).min_h(0.0)
}

pub fn columns() -> El {
    row().w_full().h_full().min_w(0.0).min_h(0.0)
}

pub fn conversation_column() -> El {
    col().grow(1.0).min_w(0.0).h_full().min_h(0.0)
}

pub fn empty_conversation(title: &str) -> El {
    col().w_full().h_full().center().child(text(title))
}

/// Non-black progressive loading placeholder inside the conversation reading area:
/// uses `--surface-canvas` with understated square-cornered `--surface-inset` skeleton rows
/// and a screen-reader-accessible `role="status"` loading indicator.
pub fn loading_conversation(loading_label: &'static str) -> El {
    let t = tokens(layout::dark());
    let pad = t.space(Space::Lg).px();
    let gap = t.space(Space::Md).px();
    let card_pad = t.space(Space::Md).px();
    let bar_gap = t.space(Space::Sm).px();
    let border = t.color("border-base");
    let card_bg = t.color("surface-inset");
    let muted = t.color("text-muted");
    let skeleton_bar = |width_frac: f32, height: f32| {
        el().w_frac(width_frac)
            .h(height)
            .fill(border)
            .opacity(0.32)
            .a11y_hidden()
    };
    let skeleton_card = |lines: &[(f32, f32)]| {
        let mut card = col()
            .w_full()
            .padding(card_pad)
            .gap(bar_gap)
            .fill(card_bg)
            .border(1.0, border)
            .a11y_hidden();
        for &(w, h) in lines {
            card = card.child(skeleton_bar(w, h));
        }
        card
    };
    col()
        .key("history-loading-skeleton")
        .w_full()
        .h_full()
        .reading_surface()
        .padding(pad)
        .gap(gap)
        .justify_end()
        .child(skeleton_card(&[(0.22, 12.0), (0.86, 14.0), (0.64, 14.0)]))
        .child(skeleton_card(&[
            (0.18, 12.0),
            (0.92, 14.0),
            (0.78, 14.0),
            (0.45, 14.0),
        ]))
        .child(
            row()
                .w_full()
                .justify_center()
                .pt(t.space(Space::Xs).px())
                .child(
                    text(loading_label)
                        .font(t.text(TextRole::Small))
                        .color(muted)
                        .role("status")
                        .label_static(loading_label),
                ),
        )
}

/// Non-interactive composer chrome shown during pending session selection so the
/// bottom input frame never vanishes into a black void while placement confirms.
pub fn pending_composer_shell(layout: crate::interruption::SessionLayout) -> El {
    let t = tokens(layout::dark());
    let pad = t.space(Space::Md).px();
    let border = t.color("border-base");
    let min_h = layout.composer_min.max(44.0);
    col()
        .key("pending-composer-shell")
        .w_full()
        .padding(pad)
        .border_sides([1.0, 0.0, 0.0, 0.0], border)
        .inert()
        .a11y_hidden()
        .child(
            el().w_full()
                .h(min_h)
                .fill(t.color("surface-field"))
                .border(1.0, border),
        )
}

pub fn panel(width: f32, floating: bool) -> El {
    let base = col()
        .h_full()
        .min_h(0.0)
        .fill(tokens(layout::dark()).color("surface-secondary"));
    if floating { cover(base) } else { base.w(width) }
}

pub fn cover(element: El) -> El {
    element.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
}

pub fn viewport_probe<S: 'static>(
    touch: bool,
    on_layout: impl Fn(&mut S, [f32; 4], &mut Tx) + 'static,
) -> El {
    rune::el()
        .key(if touch {
            "shell-viewport-touch"
        } else {
            "shell-viewport-pointer"
        })
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .inert()
        .a11y_hidden()
        .on_layout_tx(on_layout)
}

pub fn floating_notice(notice: El) -> El {
    let inset = tokens(layout::dark()).space(Space::Sm).px();
    row()
        .pin(None, Some(inset), Some(inset), None)
        .raise()
        .child(notice)
}

pub fn header(left: bool, right: bool, touch: bool, actions: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    let inset = |reserve| {
        if reserve {
            t.space(Space::Xs).px() + control_size(touch) + t.space(Space::Sm).px()
        } else {
            t.space(Space::Md).px()
        }
    };
    let line = t.number("panel-header-action-center").px() * 2.0;
    let border = t.metric("tabActive", "borderBottomWidth").px();
    col()
        .w_full()
        .h(t.length(Length::PanelHeader).px())
        .fill(t.color("surface-shade-light"))
        .border_sides([0.0, 0.0, border, 0.0], t.color("tab-border"))
        .child(
            row()
                .key("session-header-actions")
                .w_full()
                .min_w(0.0)
                .h(line)
                .pl(inset(left))
                .pr(inset(right))
                .items_center()
                .gap(t.space(Space::Xs).px())
                .children(actions),
        )
}

/// Compact muted single-line session title rendered in the lower band of the fixed 60 px header
/// when the left sidebar is collapsed or on narrow viewports, matching Solid
/// `.session-header-active-title` (`13px`, weight `500`, `max-width: 32rem`).
pub fn header_active_title(title: &str) -> El {
    let t = tokens(layout::dark());
    let font = rune::TextStyle::new(13.0, 500.0).lh(16.0);
    text(title)
        .font(font)
        .color(t.color("text-secondary"))
        .opacity(0.5)
        .max_w(512.0)
        .truncate()
        .shrink()
        .min_w(0.0)
}

/// Fixed 60 px conversation header keeping its action row on the shared 54 px action line
/// (`--panel-header-action-center: 27px`) and pinning an optional single-line session title
/// in the lower 23 px band, matching Solid `.session-toolbar`.
pub fn header_two_row(
    left: bool,
    right: bool,
    touch: bool,
    top_actions: impl IntoIterator<Item = El>,
    title_row: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let inset = |reserve| {
        if reserve {
            t.space(Space::Xs).px() + control_size(touch) + t.space(Space::Sm).px()
        } else {
            t.space(Space::Sm).px()
        }
    };
    let header_h = t.length(Length::PanelHeader).px();
    let action_h = t.number("panel-header-action-center").px() * 2.0;
    let title_h = (header_h - 37.0).max(0.0);
    let border = t.metric("tabActive", "borderBottomWidth").px();
    let pad_x = t.space(Space::Sm).px();
    col()
        .w_full()
        .h(header_h)
        .fill(t.color("surface-shade-light"))
        .border_sides([0.0, 0.0, border, 0.0], t.color("tab-border"))
        .children(title_row.map(|heading| {
            row()
                .key("session-header-title-row")
                .pin(Some(0.0), None, Some(0.0), Some(0.0))
                .h(title_h)
                .px(pad_x)
                .items_center()
                .justify_center()
                .child(heading)
        }))
        .child(
            row()
                .key("session-header-actions")
                .w_full()
                .min_w(0.0)
                .h(action_h)
                .pl(inset(left))
                .pr(inset(right))
                .items_center()
                .gap(t.space(Space::Xs).px())
                .children(top_actions),
        )
}

pub fn header_overflow_trigger<S: 'static>(
    label: &'static str,
    open: bool,
    touch: bool,
    first_item: &'static str,
    last_item: &'static str,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
    open_menu: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::icon_button::IconButton::disclosure(&crate::icons::MORE_HORIZONTAL, label, open)
        .control_size(if touch {
            ControlSize::Large
        } else {
            ControlSize::Regular
        })
        .on_press_tx(move |s, tx| {
            toggle(s, tx);
            if !open {
                if tx.by_keys() || tx.press_point().is_none() {
                    tx.focus(first_item, true);
                } else {
                    tx.focus("session-header-actions-popover", false);
                }
            }
        })
        .build()
        .on_key(move |s, event, tx| {
            if event.mods != rune::Mods::default() {
                return false;
            }
            let target = match event.key {
                rune::Key::Down | rune::Key::Enter => first_item,
                rune::Key::Up => last_item,
                _ => return false,
            };
            open_menu(s, tx);
            tx.focus(target, true);
            true
        })
}

pub fn header_overflow_menu<S: 'static>(
    anchor: &str,
    bounds: &str,
    label: &str,
    items: Vec<El>,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let body = col()
        .key("session-header-actions-popover")
        .role("menu")
        .label(label)
        .focus_group()
        .focusable(true)
        .tab_index(-1)
        .focus_return(anchor)
        .modal_tx(true, dismiss)
        .w(220.0)
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .children(items);
    rune_kit::popover::anchored(
        &kit(dark),
        body,
        anchor,
        rune_kit::Placement::BottomEnd,
        t.popover_gap(),
    )
    .anchored_in(bounds)
}

pub fn header_overflow_item<S: 'static>(
    key: &'static str,
    glyph: &'static Icon,
    label: &str,
    active: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let press = Rc::new(press);
    let click = press.clone();
    let min_h = if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        32.0
    };
    row()
        .key(key)
        .w_full()
        .min_h(min_h)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .items_center()
        .gap(t.space(Space::Sm).px())
        .role("menuitem")
        .label(label)
        .focusable(true)
        .cursor(rune::Cursor::Pointer)
        .no_focus_ring()
        .focus_highlight(t.color("menu-item-hover-bg"))
        .fill(if active {
            t.color("menu-item-selected-bg")
        } else {
            rune::Color::TRANSPARENT
        })
        .hover(t.color("menu-item-hover-bg"))
        .child(
            rune::icon(glyph, t.length(Length::Icon).px())
                .color(if active {
                    t.color("text-primary")
                } else {
                    t.color("text-secondary")
                })
                .a11y_hidden(),
        )
        .child(
            text(label)
                .font(t.text(TextRole::Body))
                .color(t.color("text-primary"))
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .on_press_tx(move |s, tx| click(s, tx))
        .on_key(enter_action(press))
}

pub fn control(icon: &'static Icon, label: &'static str, touch: bool) -> IconButton {
    IconButton::new(icon)
        .label(label)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(if touch {
            ControlSize::Large
        } else {
            ControlSize::Regular
        })
}

pub fn older_button<S: 'static>(
    label: &'static str,
    busy: bool,
    activate: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    crate::icon_button::IconButton::action(&icons::UP, label)
        .control_size(ControlSize::Regular)
        .disabled(busy)
        .key("older")
        .on_press_tx(activate)
        .build()
}

pub fn session_row<S: 'static>(
    title: &str,
    selected: bool,
    disabled: bool,
    select: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let mut row = SidebarRow::new(title).selected(selected);
    if !disabled {
        row = row.on_select(select);
    }
    row.build(&kit(layout::dark())).disabled(disabled)
}

fn control_size(touch: bool) -> f32 {
    tokens(layout::dark())
        .length(if touch {
            Length::TouchCompact
        } else {
            Length::IconButton
        })
        .px()
}

pub fn toggle<S: 'static>(
    icon: &'static Icon,
    label: &'static str,
    key: &'static str,
    leading: bool,
    touch: bool,
    open: bool,
    activate: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let side = t.space(Space::Xs).px();
    let top = t.number("panel-header-action-center").px() - control_size(touch) / 2.0;
    let button = crate::icon_button::IconButton::disclosure(icon, label, open)
        .no_help()
        .control_size(if touch {
            ControlSize::Large
        } else {
            ControlSize::Regular
        })
        .activate_on_space(false)
        .key(key)
        .on_press_tx(activate)
        .build();
    let size = control_size(touch);
    row()
        .size(size, size)
        .center()
        .pin(
            leading.then_some(side),
            Some(top),
            (!leading).then_some(side),
            None,
        )
        .raise()
        .child(button)
}

pub fn panel_title(title: &str) -> El {
    let t = tokens(layout::dark());
    text(title)
        .font(t.text(TextRole::Small))
        .color(t.color("text-muted"))
        .truncate()
        .min_w(0.0)
        .shrink()
}

pub fn spacer() -> El {
    el().grow(1.0).min_w(0.0)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceDot {
    Ready,
    Pending,
    Error,
    Stopped,
}

pub fn status_dot(state: ServiceDot) -> El {
    let t = tokens(layout::dark());
    let size = t.space(Space::Sm).px();
    let color = match state {
        ServiceDot::Ready => t.color("status-ready-fg"),
        ServiceDot::Pending => t.color("status-starting-fg"),
        ServiceDot::Error => t.color("status-error-fg"),
        ServiceDot::Stopped => t.color("text-muted"),
    };
    el().size(size, size)
        .radius(size * 0.5)
        .fill(color)
        .a11y_hidden()
}

pub fn compact_switch<S: 'static>(
    label: &str,
    checked: bool,
    disabled: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    rune_kit::Switch::new(checked)
        .control_size(ControlSize::Small)
        .label(label)
        .hide_label()
        .disabled(disabled)
        .on_toggle(toggle)
        .build(&kit(layout::dark()))
}

pub fn service_row(leading: Option<El>, title: &str, trailing: impl IntoIterator<Item = El>) -> El {
    let mut line = row().full_width().center_y().separate(Space::Xs);
    if let Some(lead) = leading {
        line = line.child(lead);
    }
    line.child(text(title).truncate().min_w(0.0).grow(1.0).shrink())
        .children(trailing)
}

pub fn service_header(trailing: impl IntoIterator<Item = El>) -> El {
    row()
        .full_width()
        .center_y()
        .separate(Space::Sm)
        .child(spacer())
        .children(trailing)
}

pub fn service_heading_row(title: &str, trailing: impl IntoIterator<Item = El>) -> El {
    row()
        .full_width()
        .center_y()
        .separate(Space::Xs)
        .child(
            text(title)
                .text_role(TextRole::Button)
                .role("heading")
                .truncate()
                .min_w(0.0)
                .grow(1.0)
                .shrink(),
        )
        .children(trailing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_configures_macos_text_smoothing_as_the_web_app_draws_it() {
        // The web app's `-webkit-font-smoothing: antialiased` is Rune's `Off` on macOS; other
        // platforms keep Rune's default.
        let expected = if cfg!(target_os = "macos") {
            rune::FontSmoothing::Off
        } else {
            rune::FontSmoothing::default()
        };
        let spec = AppSpec::new("CodeNomad", (320.0, 200.0), || (), |_, _| rune::el());
        let rt = app(spec, |_, _| CloseResponse::Close, |_, _| {}, false, "en")
            .headless_runtime((320.0, 200.0), rune::Env::new(true, 1.0));
        assert_eq!(rt.font_smoothing(), expected);
    }

    #[test]
    fn secondary_windows_use_standard_chrome_without_full_size_traffic_light_overlap() {
        let spec = AppSpec::new(
            "Settings",
            (640.0, 480.0),
            || std::cell::Cell::new(None::<f32>),
            |slot, cx| {
                slot.set(Some(cx.titlebar_inset()));
                rune::el()
            },
        );
        let mut rt = window(rune::WindowSpec::new("settings", spec))
            .app
            .headless_runtime((640.0, 480.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        assert_eq!(rt.state.get(), Some(0.0));
    }

    #[test]
    fn focus_group_exposes_sidebar_rows_and_activates_them_with_enter() {
        let mut rt = rune::Runtime::new(
            0_usize,
            |_, _| {
                col().role("list").focus_group().child(
                    session_row("A", false, false, |count: &mut usize, _| *count += 1)
                        .key("session-a"),
                )
            },
            (180.0, 100.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("session-a", true));
        rt.frame(0.0);
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods::default(),
        });
        rt.frame(0.01);
        assert_eq!(rt.state, 1);
    }

    #[test]
    fn enter_activates_a_caption_menu() {
        let mut rt = rune::Runtime::new(
            0_usize,
            |_, _| titlebar_menu("View", |count: &mut usize, _| *count += 1).key("view-menu"),
            (180.0, 100.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("view-menu", true));
        rt.frame(0.0);
        rt.key(rune::KeyEvent {
            key: rune::Key::Enter,
            mods: rune::Mods::default(),
        });
        rt.frame(0.01);
        assert_eq!(rt.state, 1);
    }

    #[test]
    fn panel_tabs_web_mirror_groups_tabs_under_tablist() {
        let mut rt = rune::Runtime::new(
            0_usize,
            |chosen, _| {
                panel_tabs("Right panel", &["Status", "Files"], *chosen, |s, i, _| {
                    *s = i;
                })
            },
            (280.0, 60.0),
            rune::Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let items: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
        let tablist_index = items
            .iter()
            .position(|e| e["o"] == "tablist" && e["t"] == "Right panel")
            .unwrap_or_else(|| panic!("missing panel tablist in web mirror: {}", rt.a11y_json()));
        let tabs: Vec<_> = items.iter().filter(|e| e["o"] == "tab").collect();
        assert_eq!(tabs.len(), 2, "real web mirror: {}", rt.a11y_json());
        assert!(
            tabs.iter().all(|tab| {
                let mut ancestor = tab["a"].as_u64().map(|index| index as usize);
                while let Some(index) = ancestor {
                    if index == tablist_index {
                        return true;
                    }
                    ancestor = items[index]["a"].as_u64().map(|next| next as usize);
                }
                false
            }),
            "panel tabs must be grouped inside tablist: {}",
            rt.a11y_json()
        );
        assert!(
            tabs.iter()
                .any(|tab| tab["t"] == "Status" && tab["se"] == true)
        );
        assert!(
            tabs.iter()
                .any(|tab| tab["t"] == "Files" && tab["se"] == false)
        );
    }

    #[test]
    fn older_button_web_mirror_exposes_disabled_state() {
        for busy in [false, true] {
            let mut rt = rune::Runtime::new(
                busy,
                |busy, _| older_button("Older messages", *busy, |_: &mut bool, _| {}),
                (180.0, 60.0),
                rune::Env::new(false, 1.0),
            );
            rt.frame(0.0);
            let items: Vec<serde_json::Value> = serde_json::from_str(&rt.a11y_json()).unwrap();
            let button = items
                .iter()
                .find(|item| item["k"] == "button" && item["t"] == "Older messages")
                .unwrap_or_else(|| panic!("missing older button: {}", rt.a11y_json()));
            assert_eq!(button.get("dis") == Some(&serde_json::json!(true)), busy);
        }
    }

    #[test]
    fn theme_layout_copy_matches_the_shell() {
        let theme: serde_json::Value =
            serde_json::from_str(include_str!("../assets/theme.json")).unwrap();
        for (key, value) in [
            ("rightDrawerWidth", PANEL_DEFAULT[1]),
            ("minimumRightDrawerWidth", PANEL_MIN[1]),
            ("minimumSessionCenterWidth", CENTER_MIN),
        ] {
            assert_eq!(
                theme["layout"][key].as_f64().map(|v| v as f32),
                Some(value),
                "{key}"
            );
        }
    }
}
