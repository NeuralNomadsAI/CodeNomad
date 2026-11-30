//! Semantic theme primitives for Web Preview and SideCar surfaces.
use crate::{
    Length, Space, TextRole, field_kit,
    file_row_actions::icons::EXTERNAL_LINK,
    layout::{self, Layout},
    shell::icons::{BACK, FORWARD, GLOBE},
    tokens,
    workspace_tree::icons::REFRESH_CW,
};
use rune::{El, Icon, TextEdit, Tx, col, el, icon, row, text};
use std::rc::Rc;

fn toolbar_icon_button<S: 'static>(
    key: &'static str,
    glyph: &'static Icon,
    label: &str,
    active: Option<bool>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let side = t.length(Length::IconButton).px();
    let outline = t.metric("windowIconFocus", "outlineWidth").px();
    let pressed = active == Some(true) && !disabled;
    let fill = t.color(if pressed {
        "icon-toggle-active-bg"
    } else {
        "surface-canvas"
    });
    let ink = t.color(if pressed {
        "text-primary"
    } else {
        "icon-button-color"
    });
    let mut button = row()
        .key(key)
        .size(side, side)
        .center()
        .role("button")
        .label(label)
        .help(label)
        .focusable(!disabled)
        .disabled(disabled)
        .fill(fill)
        .border(outline, t.color("border-base"))
        .border_layout()
        .focus_ring(
            outline,
            t.metric("windowIconFocus", "outlineOffset").px(),
            t.color("focus-ring-color"),
        )
        .child(
            icon(glyph, t.length(Length::Icon).px())
                .color(ink)
                .a11y_hidden(),
        );
    if let Some(checked) = active {
        button = button.checked(checked);
    }
    if disabled {
        button.opacity(0.55)
    } else {
        let press = Rc::new(press);
        let enter = press.clone();
        button
            .hover(t.color(if pressed {
                "icon-toggle-active-bg"
            } else {
                "surface-hover"
            }))
            .on_key(move |s: &mut S, event, tx| {
                if event.key != rune::Key::Enter || event.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    enter(s, tx);
                }
                true
            })
            .on_press_tx(move |s, tx| press(s, tx))
    }
}

/// Session header globe button toggling Web Preview <-> Chat.
/// Flat borderless `.icon-toggle` matching neighboring session header buttons (BA19).
pub fn header_toggle<S: 'static>(
    label: &str,
    active: bool,
    disabled: bool,
    touch: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let active_on = active && !disabled;
    let k = crate::shell::icon_toggle_kit(dark, active_on);
    let action = Rc::new(press);
    let enter = action.clone();
    let mut btn = rune_kit::IconButton::new(&GLOBE)
        .label(label)
        .help(label)
        .variant(rune_kit::IconButtonVariant::GhostMuted)
        .control_size(if touch {
            rune_kit::ControlSize::Large
        } else {
            rune_kit::ControlSize::Regular
        })
        .disabled(disabled);
    if !disabled {
        let click = action.clone();
        btn = btn.on_press_tx(move |s, tx| click(s, tx));
    }
    let mut built = btn.build(&k).checked(active).key("session-preview-toggle");
    if active_on {
        built = built.fill(t.color("icon-toggle-active-bg"));
    }
    if disabled {
        built
    } else {
        built.on_key(move |s: &mut S, event, tx| {
            if event.key != rune::Key::Enter || event.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                enter(s, tx);
            }
            true
        })
    }
}

/// Top navigation toolbar for Web Preview and SideCar views, hosting `close_button` at upper right.
#[allow(clippy::too_many_arguments)]
pub fn toolbar<S: 'static>(
    title: &str,
    locked_base: Option<&str>,
    address: &TextEdit,
    address_label: &str,
    address_placeholder: &str,
    can_back: bool,
    can_forward: bool,
    back_label: &str,
    forward_label: &str,
    refresh_label: &str,
    go_label: &str,
    external_label: &str,
    on_back: impl Fn(&mut S, &mut Tx) + 'static,
    on_forward: impl Fn(&mut S, &mut Tx) + 'static,
    on_refresh: impl Fn(&mut S, &mut Tx) + 'static,
    on_edit: impl Fn(&mut S) -> &mut TextEdit + 'static,
    on_submit: impl Fn(&mut S, &mut Tx) + 'static,
    on_external: impl Fn(&mut S, &mut Tx) + 'static,
    close_button: El,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let submit = Rc::new(on_submit);
    let submit_for_key = submit.clone();
    let submit_for_btn = move |s: &mut S, tx: &mut Tx| submit(s, tx);

    let address_input = layout::hinted_field(address, address_placeholder)
        .label(address_label)
        .input_mode(rune::InputMode::Url)
        .autofill(rune::Autofill::Off)
        .on_edit(on_edit)
        .on_key(move |s: &mut S, event, tx| {
            if event.key == rune::Key::Enter && event.mods == rune::Mods::default() {
                if !tx.key_repeat() {
                    submit_for_key(s, tx);
                }
                return true;
            }
            false
        })
        .build(&field_kit(dark))
        .key("web-preview-address");

    let mut address_row = row()
        .grow(1.0)
        .shrink()
        .min_w(120.0)
        .center_y()
        .separate(Space::Xs);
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
    address_row = address_row.child(address_input.grow(1.0).shrink());

    row()
        .key("web-preview-toolbar")
        .role("toolbar")
        .label(title)
        .full_width()
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .separate(Space::Xs)
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(toolbar_icon_button(
            "web-preview-back",
            &BACK,
            back_label,
            None,
            !can_back,
            on_back,
        ))
        .child(toolbar_icon_button(
            "web-preview-forward",
            &FORWARD,
            forward_label,
            None,
            !can_forward,
            on_forward,
        ))
        .child(toolbar_icon_button(
            "web-preview-refresh",
            &REFRESH_CW,
            refresh_label,
            None,
            false,
            on_refresh,
        ))
        .child(address_row)
        .child(layout::button_tx(go_label, false, submit_for_btn).key("web-preview-go"))
        .child(toolbar_icon_button(
            "web-preview-external",
            &EXTERNAL_LINK,
            external_label,
            None,
            false,
            on_external,
        ))
        .child(close_button)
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
            .full_height()
            .remaining()
            .fill(t.color("surface-canvas"))
            .on_layout_tx(on_measure)
            .child(content),
    )
}

/// Centered status card inside the viewport (ownership conflict, fallback, or occluded backdrop).
pub fn status_card(title: &str, detail: Option<&str>, actions: Vec<El>) -> El {
    let t = tokens(layout::dark());
    let mut card = col()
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
                .wrap(),
        );
    if let Some(detail) = detail.filter(|d| !d.is_empty()) {
        card = card.child(
            text(detail)
                .text_role(TextRole::MonoSmall)
                .color(t.color("text-secondary"))
                .literal_direction()
                .wrap(),
        );
    }
    if !actions.is_empty() {
        card = card.child(layout::action_row().children(actions));
    }
    el().full_width()
        .full_height()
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

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn web_preview_toolbar_and_viewport_render_with_square_chrome() {
        let mut rt = Runtime::new(
            TextEdit::new("http://localhost:3000/"),
            |edit, cx| {
                layout::render(cx, |_| {
                    let bar = toolbar(
                        "Web preview",
                        None,
                        edit,
                        "Preview URL",
                        "https://staging.example.com",
                        true,
                        false,
                        "Back",
                        "Forward",
                        "Refresh",
                        "Go",
                        "Open",
                        |_, _| {},
                        |_, _| {},
                        |_, _| {},
                        |e| e,
                        |_, _| {},
                        |_, _| {},
                        el().key("web-preview-close"),
                    );
                    viewport_shell(
                        bar,
                        None,
                        status_card("Preview open in another tab", None, Vec::new()),
                        |_: &mut TextEdit, _, _| {},
                    )
                })
            },
            (960.0, 640.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find("web-preview-toolbar").is_some());
        assert!(rt.find("web-preview-viewport").is_some());
        assert!(rt.find("web-preview-back").is_some());
        assert!(rt.find("web-preview-forward").is_some());
        assert!(rt.find("web-preview-refresh").is_some());
        assert!(rt.find("web-preview-go").is_some());
        assert!(rt.find("web-preview-external").is_some());
    }
}
