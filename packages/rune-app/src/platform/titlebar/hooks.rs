use crate::State;
use rune::Tx;
use rune_theme_codenomad::shell;

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[derive(Clone, Copy)]
pub(crate) struct MenuHooks {
    pub(crate) app_locale: fn(&State) -> &'static str,
    pub(crate) refresh_settings: fn(&State),
    pub(crate) shortcut_label: fn(&State, &str) -> String,
    pub(crate) show_timeline: fn(&State) -> bool,
    pub(crate) toggle_message_timeline: fn(&State) -> bool,
    pub(crate) open_info: fn(&mut State),
    #[cfg(any(windows, target_os = "linux"))]
    pub(crate) request_quit: fn(&mut State, &mut Tx),
    pub(crate) request_quit_completely: fn(&mut State, &mut Tx),
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
#[derive(Clone, Copy)]
pub(crate) struct LauncherHooks {
    pub(crate) browse: fn(&mut State, &mut Tx),
    pub(crate) trigger_desktop_update_check: fn(&mut State, &mut Tx),
    pub(crate) reload_session: fn(&mut State, String, &mut Tx),
    pub(crate) refresh_projects: fn(&mut State),
    pub(crate) list: fn(&mut State, bool),
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Copy)]
pub(crate) struct ShellHooks {
    pub(crate) open_popup_fallback: fn(&mut State, shell::PopupMenuRequest, &mut Tx),
    #[cfg(windows)]
    pub(crate) dispatch_repeat_shortcut: fn(&mut State, &rune::KeyEvent, &mut Tx),
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) can_open_workspace: fn(&State) -> bool,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) open_workspace:
        fn(&mut State, crate::platform::workspace_open::WorkspaceTarget) -> bool,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) shortcut_blocked_for_menu: fn(&State) -> bool,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) launcher_replaces_project: fn(&State) -> bool,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) toggle_panel: fn(&mut State, usize, &mut Tx),
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) zoom_reset: fn(&mut State, &mut Tx),
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) zoom_in: fn(&mut State, &mut Tx),
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) zoom_out: fn(&mut State, &mut Tx),
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) toggle_command_palette: fn(&mut State, &mut Tx),
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) open_help_home: fn(&mut State, &mut Tx),
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) open_sponsor_page: fn(&mut State, &mut Tx),
}

#[derive(Clone, Copy)]
pub(crate) struct Hooks {
    pub(crate) close_request: fn(&mut State, &mut Tx) -> shell::CloseResponse,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) on_main_window_ready: fn(&mut State, rune::WindowHandle),
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) open_url: fn(&mut State, &str, &mut Tx),
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) shell: ShellHooks,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) launcher: LauncherHooks,
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) apply_composer_edit: fn(&mut State, &str, &mut Tx),
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    pub(crate) menu: MenuHooks,
}

impl super::MenuState {
    pub(crate) fn new(hooks: Hooks) -> Self {
        Self {
            hooks,
            #[cfg(any(windows, target_os = "linux"))]
            devtools: None,
            #[cfg(target_os = "macos")]
            native: Default::default(),
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            native_locale: Default::default(),
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            native_locale_repaint: Default::default(),
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            open: None,
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            compact: Default::default(),
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            open_in_submenu: false,
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            edit_target: None,
            #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
            scope: None,
        }
    }
}

/// The main window's native event hook: the first pointer or touch input ends the startup touch
/// posture, then `keyboard::dead_key_event` maps dead-key presses to their physical slots.
#[cfg(windows)]
pub(super) fn window_event(s: &mut State, event: &rune::WindowEvent, tx: &mut Tx) -> bool {
    crate::platform::touch_posture::window_event(event);
    let Some((key, repeat)) = crate::platform::keyboard::dead_key_event(event) else {
        return false;
    };
    if repeat {
        (s.titlebar_menu.hooks.shell.dispatch_repeat_shortcut)(s, &key, tx);
    } else {
        tx.send_key(key);
    }
    true
}

#[cfg(all(test, any(windows, target_os = "macos", target_os = "linux")))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn startup_defaults_before_settings_snapshot_keep_hooks_and_platform_guards_safe() {
        let mut s = crate::init();
        let mut tx = Tx::default();
        assert!(matches!(
            (s.titlebar_menu.hooks.close_request)(&mut s, &mut tx),
            shell::CloseResponse::Close
        ));
        assert!(!(s.titlebar_menu.hooks.menu.app_locale)(&s).is_empty());
        assert!(!(s.titlebar_menu.hooks.menu.toggle_message_timeline)(&s));
        assert!(!crate::should_focus_existing(&s));
        crate::sync_wake_lock(&mut s);
        assert!(!s.wake_lock.desired());
    }

    #[test]
    fn cross_window_preference_sync_updates_titlebar_hooks_wake_lock_and_launch() {
        let mut s = crate::init();
        // Simulate another window updating persisted preferences on the local server.
        crate::settings::fixture_config(
            &mut s,
            "http://127.0.0.1:9898/",
            json!({
                "locale": "fr",
                "showMessageTimeline": true,
                "keepComputerAwake": true,
                "focusExistingWindowOnSecondLaunch": true,
                "hotkeyOverrides": { "open-command-palette": [{"key": "F9"}] }
            }),
        );

        assert_eq!((s.titlebar_menu.hooks.menu.app_locale)(&s), "fr");
        assert!((s.titlebar_menu.hooks.menu.show_timeline)(&s));
        assert_eq!(
            (s.titlebar_menu.hooks.menu.shortcut_label)(&s, "open-command-palette"),
            "F9"
        );
        assert!(crate::should_focus_existing(&s));
        crate::sync_wake_lock(&mut s);
        assert!(s.wake_lock.desired());

        // Toggling timeline through the titlebar hook stages the preference update
        // without mutating the confirmed snapshot before server confirmation.
        assert!((s.titlebar_menu.hooks.menu.toggle_message_timeline)(&s));
        assert!((s.titlebar_menu.hooks.menu.show_timeline)(&s));

        // Another window confirms the updated preferences on the server.
        crate::settings::fixture_config(
            &mut s,
            "http://127.0.0.1:9898/",
            json!({
                "locale": "de",
                "showMessageTimeline": false,
                "keepComputerAwake": false,
                "focusExistingWindowOnSecondLaunch": false
            }),
        );
        assert_eq!((s.titlebar_menu.hooks.menu.app_locale)(&s), "de");
        assert!(!(s.titlebar_menu.hooks.menu.show_timeline)(&s));
        assert!(!crate::should_focus_existing(&s));
        crate::sync_wake_lock(&mut s);
        assert!(!s.wake_lock.desired());
    }

    #[test]
    fn server_switch_and_reconnect_recompute_local_platform_preferences() {
        let mut s = crate::init();
        crate::settings::fixture_config(
            &mut s,
            "http://127.0.0.1:9898/",
            json!({
                "keepComputerAwake": true,
                "focusExistingWindowOnSecondLaunch": true
            }),
        );
        crate::sync_wake_lock(&mut s);
        assert!(s.wake_lock.desired());
        assert!(crate::should_focus_existing(&s));

        // Switching to a remote server disables idle wake lock and second-launch focus takeover.
        crate::settings::fixture_config(
            &mut s,
            "https://remote.example.com:9898/",
            json!({
                "keepComputerAwake": true,
                "focusExistingWindowOnSecondLaunch": true
            }),
        );
        crate::sync_wake_lock(&mut s);
        assert!(!s.wake_lock.desired());
        assert!(!crate::should_focus_existing(&s));

        // Reconnecting to the local server restores both without stale remote state.
        crate::settings::fixture_config(
            &mut s,
            "http://localhost:9898/",
            json!({
                "keepComputerAwake": true,
                "focusExistingWindowOnSecondLaunch": true
            }),
        );
        crate::sync_wake_lock(&mut s);
        assert!(s.wake_lock.desired());
        assert!(crate::should_focus_existing(&s));
        assert_eq!(s.wake_lock.transitions(), &[true, false, true]);
    }
}
