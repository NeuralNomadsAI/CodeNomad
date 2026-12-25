use super::*;
use crate::strings::with_locale;
use codenomad_client::sidecars::{PrefixMode, SideCarStatus};
use rune::{Env, Runtime};
use rune_theme_codenomad::layout;

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod floating;
mod history_and_events;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod lifecycle;
mod ownership_and_proxy;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod server_history;
mod toolbar_and_occlusion;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
mod viewport_picker;

fn test_state() -> State {
    let mut s = crate::init();
    s.screen = crate::Screen::Chat { launcher: None };
    s
}

/// The page of the window without project tabs.
fn direct() -> PreviewKey {
    PreviewKey::new("direct", "direct-session")
}
