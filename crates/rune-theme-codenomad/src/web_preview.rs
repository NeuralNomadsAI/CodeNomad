//! Semantic theme primitives for Web Preview and SideCar surfaces.
use crate::{
    Length, Space, TextRole,
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, Layout},
    search_field::SearchField,
    shell::icons::{BACK, FORWARD, GLOBE, PENCIL, PICTURE_IN_PICTURE, ROTATE_CW},
    tokens,
    workspace_tree::icons::REFRESH_CW,
};
use rune::{El, Icon, ScrollSpec, TextEdit, Tx, col, el, icon, row, text};
use std::rc::Rc;

fn toolbar_icon_button<S: 'static>(
    key: &'static str,
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    toolbar_button(key, IconButton::action(glyph, label), disabled, press)
}

fn toolbar_icon_button_mirrored<S: 'static>(
    key: &'static str,
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    toolbar_button(
        key,
        IconButton::action(glyph, label).mirror_in_rtl(true),
        disabled,
        press,
    )
}

fn toolbar_button<S: 'static>(
    key: &'static str,
    button: IconButton<S>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    button
        .profile(IconButtonProfile::ControlToolbar)
        .size(toolbar_button_side())
        .disabled(disabled)
        .on_press_tx(press)
        .build()
        .key(key)
}

fn toolbar_button_side() -> f32 {
    let t = tokens(layout::dark());
    if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        t.space(Space::Lg).px() * 2.0
    }
}

/// Session header globe button toggling Web Preview <-> Chat.
/// Flat borderless `.icon-toggle` matching neighboring session header buttons.
pub fn header_toggle<S: 'static>(
    label: &str,
    active: bool,
    disabled: bool,
    touch: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::disclosure(&GLOBE, label, active)
        .profile(IconButtonProfile::Header { touch })
        .disabled(disabled)
        .activate_on_space(false)
        .key("session-preview-toggle")
        .on_press_tx(press)
        .build()
}

/// Top navigation toolbar for Web Preview and SideCar views, hosting `close_button` at upper right.
#[allow(clippy::too_many_arguments)]
pub fn toolbar<S: 'static>(
    title: &str,
    compact: bool,
    locked_base: Option<&str>,
    address: &TextEdit,
    address_label: &str,
    address_placeholder: &str,
    can_back: bool,
    can_forward: bool,
    navigating: bool,
    back_label: &str,
    forward_label: &str,
    refresh_label: &str,
    go_label: &str,
    clear_label: &str,
    on_back: impl Fn(&mut S, &mut Tx) + 'static,
    on_forward: impl Fn(&mut S, &mut Tx) + 'static,
    on_refresh: impl Fn(&mut S, &mut Tx) + 'static,
    on_edit: impl Fn(&mut S) -> &mut TextEdit + 'static,
    on_submit: impl Fn(&mut S, &mut Tx) + 'static,
    extra_controls: impl IntoIterator<Item = El>,
    close_button: El,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let edit = Rc::new(on_edit);
    let edit_for_input = Rc::clone(&edit);
    let edit_for_clear = edit;
    let submit = Rc::new(on_submit);
    let submit_for_key = submit.clone();
    let submit_for_btn = move |s: &mut S, tx: &mut Tx| submit(s, tx);

    let address_input = SearchField::boxed(
        layout::hinted_field(address, address_placeholder)
            .label(address_label)
            .input_mode(rune::InputMode::Url)
            .autofill(rune::Autofill::Off)
            .disabled(navigating)
            .on_edit(move |s: &mut S| edit_for_input(s))
            .on_key(move |s: &mut S, event, tx| {
                if event.key == rune::Key::Enter && event.mods == rune::Mods::default() {
                    if !navigating && !tx.key_repeat() {
                        submit_for_key(s, tx);
                    }
                    return true;
                }
                false
            }),
        "web-preview-address",
    )
    .without_leading_icon()
    .clear_button(
        !navigating && !address.text.is_empty(),
        clear_label,
        move |s: &mut S, tx| {
            *edit_for_clear(s) = TextEdit::new("");
            tx.focus("web-preview-address", tx.focus_visible());
        },
    )
    .build();

    let mut address_row = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .center_y()
        .separate(Space::Sm);
    if let Some(base) = locked_base {
        address_row = address_row.child(
            el().shrink()
                .min_w(0.0)
                .px(t.space(Space::Sm).px())
                .py(t.space(Space::Xs).px())
                .fill(t.color("surface-inset"))
                .border(1.0, t.color("border-base"))
                .border_layout()
                .child(
                    text(base)
                        .text_role(TextRole::MonoSmall)
                        .color(t.color("text-secondary"))
                        .literal_direction()
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    address_row = address_row.child(address_input.grow(1.0).shrink().min_w(0.0));

    let navigation = [
        toolbar_icon_button_mirrored("web-preview-back", &BACK, back_label, !can_back, on_back),
        toolbar_icon_button_mirrored(
            "web-preview-forward",
            &FORWARD,
            forward_label,
            !can_forward,
            on_forward,
        ),
        toolbar_icon_button(
            "web-preview-refresh",
            &REFRESH_CW,
            refresh_label,
            navigating,
            on_refresh,
        ),
    ];
    let go = toolbar_icon_button_mirrored(
        "web-preview-go",
        &FORWARD,
        go_label,
        navigating,
        submit_for_btn,
    );
    if compact {
        // Wrap at the actual width. When the guest needs the remaining height,
        // only navigation scrolls; the address and close button stay in place.
        let buttons = row()
            .full_width()
            .flex_wrap()
            .separate(Space::Xs)
            .children(navigation)
            .children(extra_controls);
        let controls = row()
            .full_width()
            .shrink()
            .min_h(toolbar_button_side())
            .items_start()
            .separate(Space::Xs)
            .child(
                col()
                    .key("web-preview-navigation")
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .self_stretch()
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(buttons)
                    .hover_scrollbar(),
            )
            .child(close_button);
        toolbar_surface(col().shrink().separate(Space::Xs), title)
            .child(controls)
            .child(
                row()
                    .full_width()
                    .center_y()
                    .separate(Space::Xs)
                    .child(address_row)
                    .child(go),
            )
    } else {
        toolbar_row(title)
            .children(navigation)
            .child(address_row)
            .child(go)
            .children(extra_controls)
            .child(close_button)
    }
}

pub fn external_button<S: 'static>(label: &str, press: impl Fn(&mut S, &mut Tx) + 'static) -> El {
    toolbar_icon_button(
        "web-preview-external",
        &crate::file_row_actions::icons::EXTERNAL_LINK,
        label,
        false,
        press,
    )
}

pub fn comment_button<S: 'static>(
    label: &str,
    enabled: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    toolbar_button(
        "web-preview-comment",
        IconButton::toggle(&PENCIL, label, enabled),
        disabled,
        press,
    )
}

/// Moves the preview between the conversation and its floating window.
pub fn detach_button<S: 'static>(
    label: &str,
    detached: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    toolbar_button(
        "web-preview-detach",
        IconButton::action(&PICTURE_IN_PICTURE, label).accent_treatment(detached),
        false,
        press,
    )
}

fn toolbar_row(title: &str) -> El {
    toolbar_surface(row().center_y().separate(Space::Sm), title)
}

fn toolbar_surface(surface: El, title: &str) -> El {
    let t = tokens(layout::dark());
    surface
        .key("web-preview-toolbar")
        .role("toolbar")
        .label(title)
        .full_width()
        .min_h(toolbar_height())
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .fill(t.color("surface-canvas"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
}

pub fn dismiss_toolbar(title: &str, close_button: El) -> El {
    toolbar_row(title).child(el().grow(1.0)).child(close_button)
}

fn toolbar_height() -> f32 {
    let t = tokens(layout::dark());
    // The boxed address field surrounds its touch-sized clear button with a 1px border.
    let address_row = toolbar_button_side() + if layout::touch_controls() { 2.0 } else { 0.0 };
    address_row + t.space(Space::Sm).px() * 2.0 + 1.0
}

pub fn compact_toolbar(width: f32) -> bool {
    width < 540.0
}

pub fn minimum_session_height(compact: bool) -> f32 {
    toolbar_height()
        + minimum_canvas_height()
        + if compact {
            let t = tokens(layout::dark());
            // Reserve two navigation rows before scrolling overflow.
            (toolbar_button_side() + t.space(Space::Xs).px()) * 2.0
        } else {
            0.0
        }
}

fn minimum_canvas_height() -> f32 {
    tokens(layout::dark()).space(Space::Lg).px()
}

pub fn in_session(view: El, session: crate::interruption::SessionLayout, compact: bool) -> El {
    if session.scrolls_stack() {
        // Keep the guest reachable by scrolling even when the toolbar and dock fill the window.
        let minimum = session.history_min().max(minimum_canvas_height());
        view.min_h(minimum_session_height(compact) - minimum_canvas_height() + minimum)
    } else {
        view
    }
}

#[derive(Clone, Copy)]
pub enum ViewportIcon {
    Responsive,
    Desktop,
    Tablet,
    Mobile,
    Landscape,
}

impl ViewportIcon {
    fn glyph(self) -> &'static Icon {
        match self {
            Self::Responsive => &EXPAND,
            Self::Desktop => &MONITOR,
            Self::Tablet => &TABLET,
            Self::Mobile => &SMARTPHONE,
            Self::Landscape => &ROTATE_CW,
        }
    }
}

static EXPAND: Icon = Icon {
    name: "lucide-expand",
    view: 24.0,
    body: r#"<path d="m15 15 6 6m-6-12 6-6m0 13v5h-5m5-13V3h-5M3 16v5h5m-5 0 6-6M3 8V3h5m1 6L3 3" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};
static MONITOR: Icon = Icon {
    name: "lucide-monitor",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="3" width="20" height="14" rx="2"/><path d="M12 17v4m-4 0h8"/></g>"#,
};
static TABLET: Icon = Icon {
    name: "lucide-tablet",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="4" y="2" width="16" height="20" rx="2"/><path d="M12 18h.01"/></g>"#,
};
static SMARTPHONE: Icon = Icon {
    name: "lucide-smartphone",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="6" y="2" width="12" height="20" rx="2"/><path d="M12 18h.01"/></g>"#,
};

const VIEWPORT_PICKER: &str = "web-preview-viewport-picker";
const VIEWPORT_TRIGGER: &str = "web-preview-viewport-picker-trigger";
const VIEWPORT_LIST: &str = "web-preview-viewport-picker-content";

#[allow(clippy::too_many_arguments)]
pub fn viewport_picker<S: 'static>(
    label: &str,
    hint: &str,
    labels: &[&str],
    (selected, device): (&str, ViewportIcon),
    open: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    overlays: Option<&mut Vec<El>>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = crate::kit(dark);
    if let Some(overlays) = overlays.filter(|_| open) {
        // Keep the shared listbox anchored to the toolbar's icon-only trigger, bounded to the viewport.
        crate::select::Select::new(VIEWPORT_PICKER, labels)
            .label(label)
            .current(Some(selected))
            .open(true)
            .placement(rune_kit::Placement::BottomEnd)
            .menu_max_width(t.space(Space::Lg).px() * 16.0)
            .on_close_tx(dismiss)
            .on_choose(choose)
            .build_overlay(overlays);
    }
    let selected_option = labels
        .iter()
        .position(|&option| option == selected)
        .unwrap_or(0);
    let selected_key = format!("option{selected_option}");
    let side = t.space(Space::Lg).px();
    let chevron_size = t.space(Space::Md).px();
    let gap = t.space(Space::Xs).px();
    let mut trigger = rune_kit::Button::new(label)
        .expanded(open)
        .help(selected)
        .label_with(move |_, ink| {
            row()
                .center_y()
                .gap(gap)
                .child(icon(device.glyph(), side).color(ink).a11y_hidden())
                .child(crate::disclosure::selector_chevron(open, chevron_size).color(ink))
        })
        .on_press(move |s: &mut S, tx: &mut rune::Tx| {
            toggle(s, tx);
            if !open {
                tx.focus_when_shown(selected_key.clone(), tx.focus_visible());
            }
        })
        .build(&kit)
        .key(VIEWPORT_TRIGGER)
        .role("combobox")
        .has_popup(rune::HasPopup::Listbox)
        .controls(VIEWPORT_LIST)
        .a11y_value(selected)
        .description(hint);
    if !hint.is_empty() {
        trigger = trigger.help_row(hint);
    }
    trigger
}

/// Measured canvas host where the native child WebView2 (or WASM iframe) attaches.
pub fn viewport_shell<S: 'static>(
    toolbar: El,
    error: Option<El>,
    content: El,
    on_measure: impl Fn(&mut S, [f32; 4], &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let mut root = col()
        .key("web-preview-shell")
        .full_width()
        .full_height()
        .remaining()
        .fill(t.color("surface-canvas"))
        .child(toolbar);
    if let Some(error) = error {
        root = root.child(error);
    }
    root.child(
        el().key("web-preview-viewport")
            .full_width()
            .remaining()
            .min_h(minimum_canvas_height())
            .fill(t.color("surface-canvas"))
            .on_layout_tx(on_measure)
            .child(content),
    )
}

/// Centered status card inside the viewport (ownership conflict, fallback, or occluded backdrop).
pub fn status_card(title: &str, detail: Option<&str>, actions: Vec<El>) -> El {
    let t = tokens(layout::dark());
    let mut card = crate::card::Card::inset()
        .max_width_px(480.0)
        .pad_style(crate::card::CardPadding::Comfortable)
        .separate(Space::Sm)
        .child(
            text(title)
                .role("status")
                .text_role(TextRole::Title)
                .color(t.color("text-primary"))
                .full_width()
                .min_w(0.0)
                .wrap(),
        );
    if let Some(detail) = detail.filter(|d| !d.is_empty()) {
        card = card.child(
            text(detail)
                .text_role(TextRole::MonoSmall)
                .color(t.color("text-secondary"))
                .literal_direction()
                .full_width()
                .min_w(0.0)
                .wrap(),
        );
    }
    if !actions.is_empty() {
        card = card.child(layout::action_row().children(actions));
    }
    col()
        .key("web-preview-status-scroll")
        .full_width()
        .full_height()
        .min_w(0.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            el().full_width()
                .min_w(0.0)
                .grow(1.0)
                .center()
                .pad(Space::Lg)
                .child(card.build()),
        )
        .hover_scrollbar()
}

/// Compact summary card showing the element targeted by a preview comment (tag/label + optional
/// truncated selector).
pub fn comment_target_summary(primary: &str, selector: Option<&str>) -> El {
    let t = tokens(layout::dark());
    let mut card = crate::card::Card::inset()
        .pad_style(crate::card::CardPadding::Compact)
        .separate(Space::Xxs)
        .child(
            text(primary)
                .key("preview-comment-target-primary")
                .text_role(TextRole::Small)
                .color(t.color("text-primary"))
                .literal_direction()
                .truncate()
                .full_width()
                .min_w(0.0),
        );
    if let Some(sel) = selector.filter(|s| !s.is_empty()) {
        card = card.child(
            text(sel)
                .key("preview-comment-target-selector")
                .text_role(TextRole::MonoSmall)
                .color(t.color("text-secondary"))
                .literal_direction()
                .truncate()
                .full_width()
                .min_w(0.0),
        );
    }
    card.build().key("preview-comment-target")
}

/// Modal dialog for adding a preview comment, restoring focus to `focus_return` on Escape,
/// close button, or backdrop dismissal.
pub fn comment_dialog<S: 'static>(
    key: &str,
    title: &str,
    close_label: &str,
    focus_return: &str,
    body: El,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let on_close = Rc::new(on_close);
    let close_press = Rc::clone(&on_close);
    let close = crate::window_control::close_button(
        crate::window_control::CloseKind::Window,
        close_label,
        move |s: &mut S, tx: &mut Tx| close_press(s, tx),
    )
    .key("close");
    let header = crate::window_frame::UtilityHeader::new(title)
        .key("header")
        .surface(crate::window_frame::HeaderSurface::Plain)
        .pad_uniform(Space::Md)
        .close_control(close)
        .build();
    let card = crate::window_frame::WindowFrame::new(title)
        .key(key)
        .max_width_px(480.0)
        .shrink_content()
        .min_height_px(0.0)
        .header(header)
        .child(body)
        .elevation(crate::window_frame::WindowElevation::Overlay)
        .build()
        .focus_return(focus_return)
        .modal_tx(true, move |s: &mut S, tx: &mut Tx| on_close(s, tx));
    crate::window_frame::centered_backdrop(format!("{key}-backdrop"), card)
}

/// Compact SideCar status badge (rounded pill via `--chip-radius` per AGENTS.md).
pub fn sidecar_status_badge(label: &str, running: bool) -> El {
    let t = tokens(layout::dark());
    let ink = t.color(if running {
        "status-success"
    } else {
        "text-muted"
    });
    crate::chip::Chip::new(label)
        .tone(crate::chip::ChipTone::InsetBordered)
        .ink(ink)
        .padding(t.space(Space::Sm).px(), 2.0)
        .text_role(TextRole::Small)
        .live_status()
        .build()
}

/// Configured SideCar list row inside Settings -> SideCars.
pub fn sidecar_list_row(
    key: String,
    name: &str,
    endpoint: &str,
    base_detail: &str,
    status_label: &str,
    running: bool,
    actions: Vec<El>,
) -> El {
    let t = tokens(layout::dark());
    let info = col()
        .grow(1.0)
        .shrink()
        .min_w(160.0)
        .separate(Space::Xs)
        .child(
            text(name)
                .text_role(TextRole::Body)
                .color(t.color("text-primary"))
                .wrap_anywhere(),
        )
        .child(
            text(endpoint)
                .text_role(TextRole::MonoSmall)
                .color(t.color("text-secondary"))
                .literal_direction()
                .wrap_anywhere(),
        )
        .child(
            text(base_detail)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .literal_direction()
                .wrap_anywhere(),
        );
    let right = row()
        .center_y()
        .shrink()
        .min_w(0.0)
        .flex_wrap()
        .separate(Space::Xs)
        .child(sidecar_status_badge(status_label, running))
        .children(actions);
    row()
        .key(key)
        .full_width()
        .min_w(0.0)
        .py(t.space(Space::Sm).px())
        .flex_wrap()
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(info)
        .child(right)
}

/// Compact inline SideCar caption line (e.g. derived `/sidecars/<id>` preview under Name field).
pub fn sidecar_caption(text_value: &str) -> El {
    let t = tokens(layout::dark());
    text(text_value)
        .text_role(TextRole::Small)
        .color(t.color("text-muted"))
        .literal_direction()
        .wrap()
}

pub fn sidecar_picker_body(rows: impl IntoIterator<Item = El>, footer: Option<El>) -> El {
    col()
        .full_width()
        .shrink()
        .min_h(0.0)
        .pad(Space::Md)
        .separate(Space::Sm)
        .child(
            col()
                .full_width()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .children(rows)
                .hover_scrollbar(),
        )
        .children(footer)
}

/// Extract the native Win32 parent `HWND` from a Rune window handle.
#[cfg(target_os = "windows")]
pub fn win32_hwnd(window: &rune::WindowHandle) -> Result<isize, String> {
    window.with_raw_handle(|handle| match handle.as_raw() {
        rune::raw_window_handle::RawWindowHandle::Win32(win32) => Ok(win32.hwnd.get()),
        _ => Err("Unsupported native window handle".to_owned()),
    })?
}

/// Extract the native macOS AppKit parent `NSView` pointer from a Rune window handle.
#[cfg(target_os = "macos")]
pub fn macos_ns_view(window: &rune::WindowHandle) -> Result<usize, String> {
    window.with_raw_handle(|handle| match handle.as_raw() {
        rune::raw_window_handle::RawWindowHandle::AppKit(appkit) => {
            Ok(appkit.ns_view.as_ptr() as usize)
        }
        _ => Err("Unsupported native window handle".to_owned()),
    })?
}

/// Native Linux parent window handle extracted from Rune's `WindowHandle`.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinuxWindowHandle {
    X11(u64),
    Wayland,
}

/// Extract the native Linux parent window handle (X11 XID or Wayland marker).
#[cfg(target_os = "linux")]
pub fn linux_window_handle(window: &rune::WindowHandle) -> Result<LinuxWindowHandle, String> {
    window.with_raw_handle(|handle| match handle.as_raw() {
        rune::raw_window_handle::RawWindowHandle::Xlib(xlib) => {
            Ok(LinuxWindowHandle::X11(xlib.window as u64))
        }
        rune::raw_window_handle::RawWindowHandle::Xcb(xcb) => {
            Ok(LinuxWindowHandle::X11(u64::from(xcb.window.get())))
        }
        rune::raw_window_handle::RawWindowHandle::Wayland(_) => Ok(LinuxWindowHandle::Wayland),
        _ => Err("Unsupported native window handle".to_owned()),
    })?
}

/// Read the current DPI display scale factor for a Rune window.
pub fn display_scale(window: &rune::WindowHandle) -> f64 {
    window.scale().unwrap_or(1.0)
}

/// Shared floating window specification for a detached desktop Web Preview.
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[allow(clippy::too_many_arguments)]
pub fn floating_window_spec<S: 'static>(
    key: &'static str,
    title: impl Into<String>,
    default_size: (f32, f32),
    min_size: (f32, f32),
    main: Option<&rune::WindowHandle>,
    view: fn(&S, &mut rune::Cx<S>) -> El,
    on_ready: impl FnMut(&rune::WindowHandle) + Send + 'static,
    on_visibility: fn(&mut S, bool, &mut Tx),
    on_close: fn(&mut S, &mut Tx),
    on_created: Option<Box<dyn FnOnce(rune::WindowHandle) + Send + 'static>>,
) -> rune::SharedWindowSpec<S> {
    let spec =
        crate::shell::shared_window(rune::SharedWindowSpec::new(key, title, default_size, view))
            .min_size(min_size)
            .keep_running()
            .on_ready(on_ready)
            .on_visibility(on_visibility)
            .on_close(on_close);
    let spec = match main {
        Some(main) if cfg!(target_os = "linux") => {
            spec.options(rune::WindowOptions::default().transient_for(main.clone()))
        }
        _ => spec,
    };
    if let Some(on_created) = on_created {
        spec.on_created(move |window| on_created(window))
    } else {
        spec
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Runtime};

    #[test]
    fn viewport_picker_can_be_opened_and_changed_by_keyboard() {
        const OPTIONS: [&str; 2] = ["Viewport responsive", "Viewport bureau (1440 x 900)"];
        let mut rt = Runtime::new(
            (false, OPTIONS[0]),
            |&(open, selected), cx| {
                layout::render(cx, |_| {
                    let mut layers = Vec::new();
                    let device = if selected == OPTIONS[0] {
                        ViewportIcon::Responsive
                    } else {
                        ViewportIcon::Desktop
                    };
                    let trigger = viewport_picker(
                        "Taille du viewport",
                        "Dimensions only",
                        &OPTIONS,
                        (selected, device),
                        open,
                        |s: &mut (bool, &str), _| s.0 = true,
                        |s, _| s.0 = false,
                        |s, label, _| {
                            let selected = OPTIONS.into_iter().find(|&option| option == label);
                            *s = (false, selected.unwrap_or(s.1));
                        },
                        Some(&mut layers),
                    );
                    layout::with_overlays(col().child(trigger), layers)
                })
            },
            (320.0, 420.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains(r#""name":"Taille du viewport""#), "{tree}");
        assert!(tree.contains(r#""value":"Viewport responsive""#), "{tree}");
        assert!(tree.contains(r#""role":"combo-box""#), "{tree}");
        rt.update(|_, tx| tx.focus(VIEWPORT_TRIGGER, true));
        rt.frame(0.01);
        rt.key(KeyEvent {
            key: Key::Down,
            mods: rune::Mods {
                alt: true,
                ..Default::default()
            },
        });
        rt.frame(0.02);
        assert!(rt.state.0);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains(r#""role":"list-box""#), "{tree}");
        assert!(tree.contains(OPTIONS[1]), "{tree}");

        let key = |rt: &mut Runtime<_>, key| {
            rt.key(KeyEvent {
                key,
                mods: Default::default(),
            });
            rt.frame(0.01);
        };
        key(&mut rt, Key::End);
        let focused: Vec<_> = rt
            .elements()
            .into_iter()
            .filter(|el| el.focused)
            .map(|el| (el.role, el.label, el.key))
            .collect();
        assert!(
            rt.elements().iter().any(|el| {
                el.focused && el.role == "option" && el.label.as_deref() == Some(OPTIONS[1])
            }),
            "focused={focused:?} presented_focus={:?}",
            rt.presented_focus_key()
        );
        key(&mut rt, Key::Enter);
        assert_eq!(rt.state, (false, OPTIONS[1]));
        assert_eq!(rt.presented_focus_key(), Some(VIEWPORT_TRIGGER));
        key(&mut rt, Key::Down);
        assert!(rt.state.0);
        key(&mut rt, Key::Escape);
        assert_eq!(rt.state, (false, OPTIONS[1]));
        assert_eq!(rt.presented_focus_key(), Some(VIEWPORT_TRIGGER));
    }

    type PreviewState = (TextEdit, bool);

    fn preview_toolbar((edit, compact): &PreviewState, base: Option<&str>) -> El {
        fn noop(_: &mut PreviewState, _: &mut Tx) {}
        let picker = viewport_picker(
            "Viewport size",
            "Emulation hint",
            &["Responsive", "Desktop", "Mobile"],
            ("Responsive", ViewportIcon::Responsive),
            false,
            noop,
            noop,
            |_, _, _| {},
            None,
        );
        toolbar(
            "Web preview",
            *compact,
            base,
            edit,
            "Preview URL",
            "https://staging.example.com",
            true,
            false,
            false,
            "Back",
            "Forward",
            "Refresh",
            "Go",
            "Clear",
            noop,
            noop,
            noop,
            |s| &mut s.0,
            noop,
            [
                picker,
                comment_button("Comment", false, false, noop),
                detach_button("Floating window", false, noop),
            ],
            crate::window_control::close_button(
                crate::window_control::CloseKind::Window,
                "Close",
                noop,
            )
            .key("preview-test-close"),
        )
    }

    #[test]
    fn preview_reserves_the_guest_above_the_composer_with_mouse_or_touch() {
        for width in [240.0, 640.0, 180.0] {
            for touch in [false, true] {
                let compact = compact_toolbar(width);
                let reserve =
                    layout::with_touch_controls(touch, || minimum_session_height(compact));
                let mut rt = Runtime::new(
                    (TextEdit::new("https://example.test/"), compact),
                    |state, cx| {
                        layout::render(cx, |_| {
                            let bar = preview_toolbar(state, None);
                            let preview =
                                viewport_shell(bar, None, el(), |_: &mut PreviewState, _, tx| {
                                    tx.live_only()
                                });
                            let session = crate::interruption::SessionLayout::default();
                            crate::interruption::session_surface(session)
                                .child(in_session(preview, session, state.1))
                                .child(el().key("composer").h(44.0))
                        })
                    },
                    (width, reserve + 44.0),
                    Env::new(true, 1.0),
                );
                rt.set_touch_controls(touch);
                rt.frame(0.0);
                let bar = rt.presented("web-preview-toolbar").unwrap().0;
                let guest = rt.presented("web-preview-viewport").unwrap().0;
                let dock = rt.presented("composer").unwrap().0;
                let min = minimum_canvas_height();
                assert!(
                    bar[3] + min <= reserve && guest[3] >= min && guest[1] + guest[3] <= dock[1],
                    "{width}px touch={touch} reserve={reserve} bar={bar:?} guest={guest:?} composer={dock:?}"
                );
                if compact {
                    let (x, y) = rt.find("web-preview-navigation").unwrap();
                    rt.set_wheel_glide(false);
                    rt.wheel(x, y, -200.0);
                    for _ in 0..20 {
                        rt.frame(1.0 / 60.0);
                    }
                    let detach = rt
                        .elements()
                        .into_iter()
                        .find(|e| e.key.as_deref() == Some("web-preview-detach"))
                        .unwrap();
                    assert!(
                        detach.visible[3] >= detach.rect[3] - 0.5,
                        "{width}px touch={touch} last control {:?} visible {:?}",
                        detach.rect,
                        detach.visible
                    );
                }
            }
        }
    }

    #[test]
    fn dragging_compact_navigation_scrollbar_reveals_detach() {
        let mut rt = Runtime::new(
            (TextEdit::new("https://example.test/"), true),
            |state, cx| {
                layout::render(cx, |_| {
                    let bar = preview_toolbar(state, None);
                    viewport_shell(bar, None, el(), |_: &mut PreviewState, _, tx| {
                        tx.live_only()
                    })
                })
            },
            (155.0, minimum_session_height(true)),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let [_, top, _, height] = rt.presented("web-preview-navigation").unwrap().0;
        assert!(rt.presented("web-preview-detach").unwrap().0[1] >= top + height);
        let (x, y) = rt.find("web-preview-navigation").unwrap();
        rt.pointer_move(x, y);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        let (x, y) = rt.find("thumb").expect("navigation scrollbar on hover");
        rt.pointer_down(x, y);
        rt.pointer_move(x, top + height);
        rt.pointer_up(x, top + height);
        rt.frame(0.1);
        let [_, y, _, h] = rt.presented("web-preview-detach").unwrap().0;
        assert!(y >= top && y + h <= top + height + 0.5);
    }

    #[test]
    fn preview_still_has_a_viewport_in_a_short_scrolling_session() {
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    let session = crate::interruption::SessionLayout {
                        scroll_stack: true,
                        ..Default::default()
                    };
                    let preview = viewport_shell(
                        dismiss_toolbar("Web preview", el()),
                        None,
                        el(),
                        |_: &mut (), _, tx| tx.live_only(),
                    );
                    crate::interruption::session_surface(session)
                        .child(in_session(preview, session, false))
                        .child(el().h(44.0))
                })
            },
            (320.0, 56.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let (rect, _) = rt.presented("web-preview-viewport").unwrap();
        assert!(
            rect[3] > 1.0,
            "the web guest must have scrollable space: {rect:?}"
        );
    }

    #[test]
    fn web_preview_address_remains_editable_next_to_the_picker_on_a_narrow_canvas() {
        let mut rt = Runtime::new(
            TextEdit::new("http://localhost:3000/"),
            |edit, cx| {
                layout::render(cx, |_| {
                    let picker = viewport_picker(
                        "Viewport size",
                        "Dimensions only",
                        &["Responsive", "Desktop", "Tablet", "Mobile"],
                        ("Responsive", ViewportIcon::Responsive),
                        false,
                        |_: &mut TextEdit, _| {},
                        |_, _| {},
                        |_, _, _| {},
                        None,
                    );
                    let bar = toolbar(
                        "Web preview",
                        true,
                        None,
                        edit,
                        "Preview URL",
                        "https://staging.example.com",
                        true,
                        false,
                        false,
                        "Back",
                        "Forward",
                        "Refresh",
                        "Go",
                        "Clear",
                        |_, _| {},
                        |_, _| {},
                        |_, _| {},
                        |e| e,
                        |_, _| {},
                        Some(picker),
                        crate::window_control::close_button(
                            crate::window_control::CloseKind::Window,
                            "Close",
                            |_: &mut TextEdit, _| {},
                        )
                        .key("preview-test-close"),
                    );
                    viewport_shell(
                        bar,
                        None,
                        status_card("Preview open in another tab", None, Vec::new()),
                        |_: &mut TextEdit, _, _| {},
                    )
                })
            },
            (240.0, 640.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(
            rt.find("preview-test-close")
                .is_some_and(|(x, _)| x < 240.0)
        );
        let (x, y) = rt.find("web-preview-address").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.01);
        rt.key(rune::KeyEvent {
            key: rune::Key::Text("x".into()),
            mods: Default::default(),
        });
        rt.frame(0.02);
        assert!(rt.state.text.contains('x'));
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    #[test]
    fn floating_preview_window_uses_standard_chrome_without_traffic_light_overlap() {
        let mut app = rune::App::new(rune::AppSpec::new(
            "Main",
            (640.0, 480.0),
            || std::cell::Cell::new(None::<f32>),
            |_, _| el(),
        ));
        let _preview = app.shared_window(floating_window_spec(
            "session-web-preview",
            "Web preview",
            (640.0, 480.0),
            (480.0, 360.0),
            None,
            |slot, cx| {
                slot.set(Some(cx.titlebar_inset()));
                el()
            },
            |_| {},
            |_, _, _| {},
            |_, _| {},
            None,
        ));
        let mut rt = app.headless_runtime_with_on_ready((640.0, 480.0), Env::new(true, 1.0));
        assert!(
            rt.with_window("session-web-preview", |w| w.frame(0.0))
                .is_some()
        );
        assert_eq!(rt.state.get(), Some(0.0));
    }

    #[test]
    fn compact_toolbar_threshold_and_top_right_close_alignment() {
        assert!(compact_toolbar(500.0));
        assert!(!compact_toolbar(540.0));

        let mut rt = Runtime::new(
            (TextEdit::new("http://localhost:3000/"), true),
            |state, cx| {
                layout::render(cx, |_| {
                    preview_toolbar(state, Some("docs:4000/sidecars/docs"))
                })
            },
            (220.0, 320.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let back = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("web-preview-back"))
            .expect("back button");
        let close = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("preview-test-close"))
            .expect("close button");
        assert!(
            (close.rect[1] - back.rect[1]).abs() <= 4.0,
            "close button must remain aligned with top row of compact controls: back={:?} close={:?}",
            back.rect,
            close.rect
        );
    }

    #[test]
    fn viewport_picker_menu_fits_narrow_viewport() {
        const OPTIONS: [&str; 2] = ["Viewport responsive", "Viewport bureau (1440 x 900)"];
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    let mut layers = Vec::new();
                    let trigger = viewport_picker(
                        "Viewport size",
                        "Dimensions only",
                        &OPTIONS,
                        (OPTIONS[0], ViewportIcon::Responsive),
                        true,
                        |_: &mut (), _| {},
                        |_, _| {},
                        |_, _, _| {},
                        Some(&mut layers),
                    );
                    layout::with_overlays(col().child(trigger), layers)
                })
            },
            (220.0, 320.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let list = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(VIEWPORT_LIST))
            .expect("viewport picker listbox");
        assert!(
            list.rect[2] <= 220.0,
            "viewport picker menu width must be bounded to viewport: {:?}",
            list.rect
        );
    }
}
