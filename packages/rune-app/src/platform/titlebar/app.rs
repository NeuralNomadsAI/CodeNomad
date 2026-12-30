use super::available;
use crate::{State, strings::locale};
use rune::{AppSpec, Tx};
use rune_theme_codenomad::shell;

fn native_close_request(s: &mut State, tx: &mut Tx) -> shell::CloseResponse {
    #[cfg(not(target_arch = "wasm32"))]
    crate::platform::close_reason::arm(crate::platform::close_reason::CloseCause::CloseRequested {
        focused: crate::platform::close_reason::is_focused(),
    });
    (s.titlebar_menu.hooks.close_request)(s, tx)
}

#[cfg(not(target_arch = "wasm32"))]
fn open_url(s: &mut State, url: &str, tx: &mut Tx) {
    let f = s.titlebar_menu.hooks.open_url;
    f(s, url, tx);
}

#[cfg(not(target_arch = "wasm32"))]
fn open_popup_fallback(s: &mut State, request: shell::PopupMenuRequest, tx: &mut Tx) {
    (s.titlebar_menu.hooks.shell.open_popup_fallback)(s, request, tx);
}

#[cfg(target_os = "windows")]
fn native_notification_delivery() -> Option<crate::platform::notifications::Delivery> {
    if !shell::live_caption() || cfg!(any(test, feature = "test-support")) {
        return None;
    }
    let profile = crate::platform::data_profiles::active().ok()?;
    let key = (profile.key != codenomad_desktop_webview::DEFAULT_PROFILE_KEY)
        .then_some(profile.key.as_str());
    match crate::platform::notifications::Delivery::for_rune_profile(key) {
        Ok(delivery) => Some(delivery),
        Err(error) => {
            eprintln!("Windows notification initialization failed: {error}");
            None
        }
    }
}

pub fn run(
    spec: AppSpec<State>,
    closing: fn(&mut State, &mut Tx),
    on_rest: fn(&mut State, &mut Tx) -> bool,
    on_memory_warning: fn(&mut State, &mut Tx) -> bool,
    #[cfg(target_arch = "wasm32")] on_page_hide: fn(&mut State, &mut Tx),
) {
    #[cfg(any(target_os = "windows", target_arch = "wasm32"))]
    let init = spec.init;
    let app = shell::app(spec, native_close_request, closing, available(), locale())
        .on_rest(on_rest)
        .on_memory_warning(on_memory_warning);
    #[cfg(not(target_arch = "wasm32"))]
    let app = if let Some(placement) = crate::platform::window_placement::saved_placement() {
        shell::placed_app(app, placement)
    } else {
        app
    };
    #[cfg(not(target_arch = "wasm32"))]
    let app = crate::platform::automation::attach(app)
        .on_open_url(open_url)
        .on_popup_menu(open_popup_fallback);
    #[cfg(windows)]
    let app = app.on_window_event(super::hooks::handle_dead_key);
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    let app = if crate::platform::window_restore::open_inactive() {
        app.open_inactive()
    } else {
        app
    };
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    let app = if crate::platform::window_restore::profile_directory().is_some() {
        app.on_placement(|_, placement, _| {
            crate::platform::window_placement::observe(shell::captured_window_placement(placement));
            false
        })
    } else {
        app
    };
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    {
        let handle = app.handle();
        let updates = handle.clone();
        crate::platform::window_restore::watch(
            move || {
                crate::platform::close_reason::arm(
                    crate::platform::close_reason::CloseCause::ProfileQuit,
                );
                handle.quit();
            },
            move |policy| {
                updates.update(move |s, _| {
                    crate::platform::window_placement::profile_policy_changed(&policy.generation);
                    if let Some(ui) = s.workspace.as_mut() {
                        ui.profile_policy_changed(policy);
                    }
                });
            },
        );
    }
    #[cfg(all(unix, not(target_os = "macos"), not(mobile)))]
    let app = app.app_id(crate::platform::notifications_desktop::desktop_id());
    #[cfg(target_os = "windows")]
    let app = {
        let delivery = native_notification_delivery();
        let handle = app.handle();
        app.init(move || {
            let mut s = init();
            s.notifications.native = delivery;
            s
        })
        .on_ready(move |window| {
            crate::platform::automation::on_ready();
            crate::platform::window_placement::attach(window.clone());
            crate::platform::window_restore::ready(window);
            let window = window.clone();
            handle.update(move |s, _| {
                s.notifications.attach_window(window.clone());
                (s.titlebar_menu.hooks.on_main_window_ready)(s, window);
            });
        })
    };
    #[cfg(all(not(target_arch = "wasm32"), not(target_os = "windows")))]
    let app = {
        let handle = app.handle();
        #[cfg(target_os = "macos")]
        let menus = app.handle();
        app.on_ready(move |window| {
            #[cfg(target_os = "macos")]
            let bar = shell::MenuBar::new(menus.clone());
            crate::platform::automation::on_ready();
            #[cfg(not(mobile))]
            {
                crate::platform::window_placement::attach(window.clone());
                crate::platform::window_restore::ready(window);
            }
            let window = window.clone();
            handle.update(move |s, _| {
                #[cfg(target_os = "macos")]
                super::native_macos::attach(s, bar);
                s.notifications.attach_window(window.clone());
                (s.titlebar_menu.hooks.on_main_window_ready)(s, window);
            });
        })
    };
    #[cfg(target_arch = "wasm32")]
    let app = {
        let handle = app.handle();
        app.init(move || {
            let mut s = init();
            s.notifications.background = Some(handle);
            s
        })
        // A cached page stays live. Save the last scroll without closing the workspace.
        .on_quit(on_page_hide)
    };
    #[cfg(mobile)]
    crate::platform::notifications_desktop::prepare_mobile();
    app.run();
}
