//! Semantic theme primitives for Web Preview and SideCar surfaces.
use crate::{
    Space, TextRole,
    icon_button::IconButton,
    layout::{self, Layout},
    primitives::{BorderedIconButtonSpec, bordered_icon_button},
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
    let dark = layout::dark();
    let t = tokens(dark);
    let glyph_size = t.space(Space::Lg).px();
    let spec = BorderedIconButtonSpec {
        dark,
        side: glyph_size * 2.0,
        glyph_size,
        border_width: t.metric("windowIconFocus", "outlineWidth").px(),
        idle_fill_role: "surface-control",
        ink_role: None,
        disabled,
    };
    bordered_icon_button(button, spec, press).key(key)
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
        .control_size(if touch {
            rune_kit::ControlSize::Large
        } else {
            rune_kit::ControlSize::Regular
        })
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
            el().px(t.space(Space::Sm).px())
                .py(t.space(Space::Xs).px())
                .fill(t.color("surface-inset"))
                .border(1.0, t.color("border-base"))
                .child(
                    text(base)
                        .text_role(TextRole::MonoSmall)
                        .color(t.color("text-secondary"))
                        .literal_direction()
                        .truncate(),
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
        let controls = row()
            .full_width()
            .center_y()
            .separate(Space::Xs)
            .child(
                row()
                    .grow(1.0)
                    .flex_wrap()
                    .separate(Space::Xs)
                    .children(navigation)
                    .children(extra_controls),
            )
            .child(close_button);
        toolbar_surface(col().separate(Space::Xs), title)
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
    (t.space(Space::Lg).px() + t.space(Space::Sm).px()) * 2.0
        + t.metric("windowIconFocus", "outlineWidth").px()
}

pub fn compact_toolbar(width: f32) -> bool {
    width < 440.0
}

pub fn minimum_session_height(compact: bool) -> f32 {
    toolbar_height()
        + minimum_canvas_height()
        + if compact {
            let t = tokens(layout::dark());
            // Two extra rows leave room for navigation to wrap at high zoom.
            (t.space(Space::Lg).px() * 2.0 + t.space(Space::Xs).px()) * 2.0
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
        // Keep the shared listbox anchored to the toolbar's icon-only trigger.
        crate::select::Select::new(VIEWPORT_PICKER, labels)
            .label(label)
            .current(Some(selected))
            .open(true)
            .placement(rune_kit::Placement::BottomEnd)
            .menu_width(t.space(Space::Lg).px() * 16.0)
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
    rune_kit::Button::new(label)
        .expanded(open)
        .help(selected)
        .label_with(move |_, ink| {
            row()
                .center_y()
                .gap(gap)
                .child(icon(device.glyph(), side).color(ink))
                .child(crate::disclosure::selector_chevron(open, chevron_size).color(ink))
        })
        .on_press_tx(move |s, tx| {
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
        .description(hint)
}

/// Terse error banner inside the preview shell.
pub fn error_banner(message: &str) -> El {
    let t = tokens(layout::dark());
    row()
        .key("web-preview-error")
        .role("alert")
        .full_width()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Xs).px())
        .fill(t.color("surface-inset"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(
            text(message)
                .text_role(TextRole::UiSmall)
                .color(t.color("status-error"))
                .wrap(),
        )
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
    let mut card = col()
        .full_width()
        .min_w(0.0)
        .max_w(480.0)
        .pad(Space::Lg)
        .separate(Space::Sm)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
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
    el().full_width()
        .full_height()
        .min_w(0.0)
        .center()
        .pad(Space::Lg)
        .child(card)
}

/// Compact SideCar status badge (rounded pill via `--chip-radius` per AGENTS.md).
pub fn sidecar_status_badge(label: &str, running: bool) -> El {
    let t = tokens(layout::dark());
    let radius = t.number("pill-radius").px();
    let ink = t.color(if running {
        "status-success"
    } else {
        "text-muted"
    });
    row()
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(2.0)
        .radius(radius)
        .fill(t.color("surface-inset"))
        .border(1.0, t.color("border-base"))
        .child(text(label).text_role(TextRole::Small).color(ink))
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
        .min_w(0.0)
        .separate(Space::Xs)
        .child(
            text(name)
                .text_role(TextRole::Body)
                .color(t.color("text-primary"))
                .wrap(),
        )
        .child(
            text(endpoint)
                .text_role(TextRole::MonoSmall)
                .color(t.color("text-secondary"))
                .literal_direction()
                .wrap(),
        )
        .child(
            text(base_detail)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .literal_direction()
                .wrap(),
        );
    let right = row()
        .center_y()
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

/// Terse inline form error message for SideCars.
pub fn sidecar_error(message: &str) -> El {
    let t = tokens(layout::dark());
    text(message)
        .role("alert")
        .text_role(TextRole::UiSmall)
        .color(t.color("status-error"))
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
                .children(rows),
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
    #[cfg(target_os = "linux")]
    let spec = if let Some(main) = main {
        spec.configured_options(rune::WindowOptions::default().transient_for(main.clone()))
    } else {
        spec
    };
    #[cfg(not(target_os = "linux"))]
    let _ = main;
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
}
