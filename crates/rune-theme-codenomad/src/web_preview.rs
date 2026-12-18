//! Semantic theme primitives for Web Preview and SideCar surfaces.
mod surfaces;
#[cfg(test)]
mod tests;
mod viewport;
mod window;

pub use surfaces::{
    comment_dialog, comment_target_summary, sidecar_caption, sidecar_list_row,
    sidecar_status_badge, status_card,
};
pub use viewport::{ViewportIcon, viewport_shell, viewport_strip, viewport_trigger};
pub use window::display_scale;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
pub use window::floating_window_spec;
#[cfg(target_os = "macos")]
pub use window::macos_ns_view;
#[cfg(target_os = "windows")]
pub use window::win32_hwnd;
#[cfg(target_os = "linux")]
pub use window::{LinuxWindowHandle, linux_window_handle};

use crate::{
    Length, Space, TextRole,
    icon_button::{IconButton, IconButtonProfile},
    layout::{self, Layout},
    search_field::SearchField,
    shell::icons::{BACK, FORWARD, GLOBE, PENCIL, PICTURE_IN_PICTURE},
    tokens,
    workspace_tree::icons::REFRESH_CW,
};
use rune::{El, Icon, ScrollSpec, TextEdit, Tx, col, el, row, text};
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
    detached: bool,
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
    // Keep toolbar tooltips out of the native child WebView below: above the toolbar when
    // docked inside the main window, and horizontally along the toolbar when detached at y=0.
    let (leading_help_side, trailing_help_side) = if detached {
        (rune::Side::Right, rune::Side::Left)
    } else {
        (rune::Side::Top, rune::Side::Top)
    };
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
    .clear_help_side(trailing_help_side)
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
        toolbar_icon_button_mirrored("web-preview-back", &BACK, back_label, !can_back, on_back)
            .help_side(leading_help_side),
        toolbar_icon_button_mirrored(
            "web-preview-forward",
            &FORWARD,
            forward_label,
            !can_forward,
            on_forward,
        )
        .help_side(leading_help_side),
        toolbar_icon_button(
            "web-preview-refresh",
            &REFRESH_CW,
            refresh_label,
            navigating,
            on_refresh,
        )
        .help_side(leading_help_side),
    ];
    let go = toolbar_icon_button_mirrored(
        "web-preview-go",
        &FORWARD,
        go_label,
        navigating,
        submit_for_btn,
    )
    .help_side(trailing_help_side);
    let extra_controls = extra_controls
        .into_iter()
        .map(|control| control.help_side(trailing_help_side));
    let close_button = close_button.help_side(trailing_help_side);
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
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(buttons)
                    .hover_scrollbar()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .self_stretch(),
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
    toolbar_row(title)
        .child(el().grow(1.0))
        .child(close_button.help_above())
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
