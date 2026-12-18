use crate::platform::titlebar::ShellHooks;

pub(crate) fn titlebar_hooks() -> ShellHooks {
    ShellHooks {
        open_popup_fallback: super::render::open_popup_fallback,
        #[cfg(windows)]
        dispatch_repeat_shortcut: |s, key, tx| {
            if !super::shortcuts::modal_open(s) {
                super::shortcuts::dispatch(s, key, tx, true);
            }
        },
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        can_open_workspace: super::workspace_open::can_open,
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        open_workspace: super::workspace_open::open,
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        shortcut_blocked_for_menu: super::shortcut_blocked_for_menu,
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        launcher_replaces_project: super::launcher_replaces_project,
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        toggle_panel: super::toggle_panel,
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        zoom_reset: super::zoom_reset,
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        zoom_in: super::zoom_in,
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        zoom_out: super::zoom_out,
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        toggle_command_palette: super::command_palette::toggle,
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        open_help_home: super::shortcuts::open_help_home,
        #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
        open_sponsor_page: super::shortcuts::open_sponsor_page,
    }
}
