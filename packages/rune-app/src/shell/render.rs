#[cfg(target_arch = "wasm32")]
use crate::platform;
use crate::{State, chat, composer, settings, shell};
use rune::{Cx, El, Tx};
use rune_theme_codenomad::layout;
#[cfg(target_arch = "wasm32")]
use rune_theme_codenomad::layout::Layout;

pub(crate) fn view(s: &State, cx: &mut Cx<State>) -> El {
    rune_theme_codenomad::shell::apply_zoom(cx, s.ui_zoom);
    let shell = settings::render_with_toasts(
        s,
        cx,
        |cx| {
            #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
            if s.git.scene {
                return crate::probes::git_scene::view(s);
            }
            let base = shell::view(s, cx, chat::view::chat_view);
            let base = shell::status_services::watch_customization(s, cx, base);
            let mut layer = Vec::new();
            shell::status_background_shells::output_dialog_overlay(s, &mut layer);
            if shell::launcher_replaces_project(s) {
                crate::launcher_view::overlays(s, &mut layer);
            }
            if s.composer_active() {
                composer::view::overlays(s, &mut layer);
            }
            crate::platform::titlebar::overlay(s, &mut layer);
            shell::tab_strip::overlay(s, &mut layer);
            shell::tab_strip_menu::overlay(s, &mut layer);
            layer.extend(crate::workspace::mission_confirmation(s));
            shell::notifications::app_history_layer(s, &mut layer);
            shell::direct::layers(s, cx.is_reduced_motion(), &mut layer);
            layer.extend(shell::command_palette::overlay(s));
            layer.extend(chat::message_actions::error_overlay(s));
            #[cfg(any(
                target_arch = "wasm32",
                target_os = "windows",
                target_os = "macos",
                target_os = "linux"
            ))]
            crate::preview::comment::overlay(s, &mut layer);
            layer.extend(shell::tab_rename::overlay(s));
            layer.extend(shell::session_actions::overlay(s));
            layer.extend(shell::worktree_dialogs::overlay(s));
            layer.extend(shell::context_inspector::overlay(s));
            layer.extend(crate::panel_scripts::worktree_overlay(s));
            layer.extend(shell::temporary::overlay(s));
            layer.extend(shell::blank_cleanup::overlay(s));
            layer.extend(crate::git::discard_overlay(s));
            shell::new_instance_launcher::append_overlay(s, &mut layer);
            shell::directory_browser::append_overlay(s, cx, &mut layer);
            shell::status_services::integration_layers(s, &mut layer);
            layer.extend(shell::status_services::automation_edit_overlay(s));
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            {
                layer.extend(s.direct_authentication.dialog(s));
                shell::notifications::app_toast_layer(s, &mut layer);
            }
            // Phones add it above Settings and sign-in recovery, outside the safe area.
            #[cfg(not(mobile))]
            s.shell.popup_fallback(s, cx, &mut layer);
            let body = layout::with_overlays(base, layer);
            // Android draws the window under its system bars and keyboard: settings::render wraps the
            // shell and the in-app Settings overlay in safe_area, so measure runs in what those leave.
            #[cfg(mobile)]
            let body = body.on_layout_tx(measure);
            #[cfg(target_arch = "wasm32")]
            {
                rune::col()
                    .full_width()
                    .full_height()
                    .children(platform::pairing::required(s).then(|| platform::pairing::view(s)))
                    .child(body.remaining())
            }
            #[cfg(not(target_arch = "wasm32"))]
            body
        },
        shell::notifications::app_toast_layer,
    )
    .on_window_focus(shell::notifications::focus_changed)
    .on_hover_change(|s: &mut State, _inside, tx| {
        s.transcript_display.reading_mut().end_wheel_gesture();
        tx.live_only();
    });
    // Only while the dictation shortcut is held: a key-up handler costs typing its fast path.
    let shell = if composer::speech::shortcut_held(s) {
        shell.chain_on_key_up(composer::speech::shortcut_released)
    } else {
        shell
    };
    // Elsewhere the shell fills the window.
    #[cfg(not(mobile))]
    let shell = shell.on_layout_tx(measure);
    settings::transcript_filters::dismiss_on_escape(s, cx, shell, super::HEADER_MENU_TRIGGER)
}

impl super::Panels {
    /// Adds the open in-window menu to `layer`; its request is in view points from the window's origin.
    pub(crate) fn popup_fallback(&self, s: &State, cx: &Cx<State>, layer: &mut Vec<El>) {
        rune_theme_codenomad::shell::popup_fallback(
            cx.popup_menu_fallback_open(),
            s.popup_fallback.as_deref(),
            |s: &mut State| s.popup_fallback = None,
            layer,
        );
    }
}

/// Opens a menu the platform has no native pop-up for (Linux, phones), text fields' included.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn open_popup_fallback(
    s: &mut State,
    request: rune_theme_codenomad::shell::PopupMenuRequest,
    _: &mut Tx,
) {
    s.popup_fallback_frame = s.shell_frame;
    s.popup_fallback = Some(Box::new(request));
}

/// The size the shell and its overlays are laid out in.
fn measure(s: &mut State, bounds @ [_, _, w, h]: [f32; 4], tx: &mut Tx) {
    // A rotation or a resize moves every anchor: an in-window menu opened in another frame closes,
    // as the platform's own pop-ups do. A phone's keyboard only shortens the free area, which the
    // menu already stays inside, so its height is left out there.
    let frame = if cfg!(mobile) {
        [bounds[0], bounds[1], w, 0.0]
    } else {
        bounds
    };
    s.shell_frame = Some(frame);
    let closed = s.popup_fallback.is_some()
        && std::mem::replace(s.popup_fallback_frame.get_or_insert(frame), frame) != frame;
    if closed {
        s.popup_fallback = None;
        tx.resolve_popup_menu(None);
    }
    let changed = closed
        | chat::ToolDiffPreferences::layout(s, w)
        | crate::timeline::preview_window_layout(s, [w, h])
        | shell::notifications::measure_notices(s, bounds, tx)
        | shell::direct::measure(s, bounds, tx)
        | shell::command_palette::measure(s, bounds, tx)
        | shell::tab_rename::measure(s, bounds, tx)
        | shell::session_actions::measure(s, bounds, tx)
        | shell::worktree_dialogs::measure(s, bounds, tx)
        | shell::context_inspector::measure(s, bounds, tx)
        | shell::temporary::measure(s, bounds, tx)
        | shell::blank_cleanup::measure(s, bounds, tx)
        | shell::directory_browser::measure(s, bounds, tx)
        | shell::new_instance_launcher::measure(s, bounds, tx)
        | composer::btw::measure(s, bounds)
        | composer::live_voice::measure(s, bounds);
    if !changed {
        tx.live_only();
    }
}
