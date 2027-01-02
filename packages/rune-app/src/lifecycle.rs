#[cfg(feature = "test-support")]
use crate::{Phase, transport};
use crate::{
    files, init, platform, poll, preview, settings, setup, shell, strings, view, workspace,
};
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
use crate::{probes, transcript};
use rune::AppSpec;
use rune_theme_codenomad::layout;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn finish_desktop_exit() {
    platform::updater::finish_pending_install();
    #[cfg(not(mobile))]
    platform::data_profiles::presence::finish();
    platform::automation::finish_pending_relaunch();
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn on_fast_exit() {
    platform::window_placement::save();
    #[cfg(not(mobile))]
    platform::settle_server_starts();
    #[cfg(not(mobile))]
    platform::window_restore::finish();
    platform::data_profiles::finish_relaunch();
    platform::finish();
    finish_desktop_exit();
}

pub(crate) fn close_previews(s: &mut crate::State) {
    // Both Clear and the saved tab need to know which pages still have an owner.
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    {
        let timeout = std::time::Duration::from_secs(5);
        if !settings::startup_state::settle_local_change(s, timeout) {
            workspace::Ui::wait_for_profile_reset(s, timeout);
        }
    }
    workspace::capture_files_mode(s);
    preview::close_all(s);
}

pub(crate) fn run_app() {
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    layout::fix_control_sizes();
    platform::titlebar::run(
        AppSpec {
            setup: Some(setup),
            poll: Some(poll),
            on_key: Some(|s, event, tx| {
                strings::with_locales(
                    settings::app_locale(s),
                    s.settings.format_locale_override(),
                    || shell::keys(s, event, tx),
                )
            }),
            #[cfg(feature = "test-support")]
            scenes: &[
                ("synthetic", |s| {
                    s.messages = transport::synthetic();
                    s.phase = Phase::Ready;
                }),
                #[cfg(not(target_arch = "wasm32"))]
                ("transcript", transcript::load_scene),
                #[cfg(not(target_arch = "wasm32"))]
                ("transcript-loopback", transcript::load_loopback_scene),
                #[cfg(not(target_arch = "wasm32"))]
                ("git-changes", probes::git_scene::changes),
                #[cfg(not(target_arch = "wasm32"))]
                ("git-commits", probes::git_scene::commits),
            ],
            ..layout::app_spec(platform::desktop_window_title(), init, view)
        },
        |s, tx| {
            #[cfg(not(target_arch = "wasm32"))]
            platform::close_reason::log_close();
            s.notifications.clear_badge();
            #[cfg(any(windows, target_os = "linux"))]
            s.titlebar_menu.close_devtools();
            #[cfg(not(target_arch = "wasm32"))]
            s.preview.native_browser_hold.close();
            #[cfg(not(target_arch = "wasm32"))]
            platform::window_placement::save();
            #[cfg(not(target_arch = "wasm32"))]
            platform::automation::on_close();
            #[cfg(not(target_arch = "wasm32"))]
            platform::launch::release(s);
            platform::wake_lock::release(&mut s.wake_lock);
            files::html_preview::close(s);
            #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
            files::detached::shutdown(s);
            shell::direct::shutdown(s);
            close_previews(s);
            settings::close(s);
            workspace::finish(s, tx);
            #[cfg(not(target_arch = "wasm32"))]
            workspace::release_window_store(s);
            #[cfg(not(any(target_arch = "wasm32", mobile)))]
            platform::window_restore::close(
                rune_theme_codenomad::shell::application_quitting()
                    || platform::updater::has_pending_install(),
            );
        },
        workspace::on_rest,
        workspace::on_memory_warning,
        #[cfg(target_arch = "wasm32")]
        |s, _| crate::chat::session_cache::flush(s),
    );
    // On Android this point is the launch: Rune returns at once and the activity runs the app.
    if cfg!(target_os = "android") {
        return;
    }
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    platform::settle_server_starts();
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    platform::window_restore::finish();
    #[cfg(not(target_arch = "wasm32"))]
    platform::data_profiles::finish_relaunch();
    platform::finish();
}
