#[cfg(any(target_arch = "wasm32", mobile))]
use super::web;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use super::{Preferences, memory, notification_settings, providers, responsive::Section, view};
use crate::State;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use crate::strings;
use rune::El;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(crate) fn is_open(s: &State) -> bool {
    s.settings
        .window
        .as_ref()
        .is_some_and(|(_, token, _)| Rc::strong_count(token) > 1)
}

pub(crate) fn entries(s: &State, touch: bool, skip_tab: bool) -> impl IntoIterator<Item = El> {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    return [rune_theme_codenomad::tabs::BarAction::Settings
        .window_action(
            touch,
            strings::t("settings.title"),
            is_open(s),
            open_from_bar,
        )
        .tab_index(if skip_tab { -1 } else { 0 })
        .key("open-preferences")];
    #[cfg(any(target_arch = "wasm32", mobile))]
    return [web::entry(s, touch, skip_tab)];
}

pub(crate) fn direct_entry(s: &State, touch: bool, skip_tab: bool) -> El {
    if s.workspace.is_none() && s.settings.shared.borrow().backend.is_some() {
        rune_theme_codenomad::layout::action_row().children(entries(s, touch, skip_tab))
    } else {
        rune::el()
    }
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
fn open(s: &mut State) {
    s.shell.leave_project();
    open_window(s, None);
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
fn open_from_bar(s: &mut State) {
    if let Some((window, token, _)) = &s.settings.window
        && Rc::strong_count(token) > 1
    {
        if !rune_theme_codenomad::automation::refuse_native_activation(
            "Automation cannot activate the separate Preferences window",
        ) {
            window.focus();
        }
    } else {
        open(s);
    }
}

pub(crate) fn open_preferences(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    open(s);
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::open(s);
}

pub(crate) fn open_providers(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    open_window(s, Some(Section::Providers));
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::open_providers(s);
}

pub(crate) fn open_remote(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    open_window(s, Some(Section::Remote));
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::open_remote(s);
}

pub(crate) fn open_sidecars(s: &mut State) {
    use super::opencode::remote::Target;
    let target = s
        .screen
        .launcher()
        .and_then(|l| l.saved_server.as_ref())
        .map_or(Target::Local, |server| {
            Target::Remote(server.profile.id.clone())
        });
    s.settings.shared.borrow_mut().sidecar_request = Some(target);
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    open_window(s, Some(Section::SideCars));
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::open_sidecars(s);
}

pub(crate) fn open_opencode(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    open_window(s, Some(Section::OpenCode));
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::open_opencode(s);
}

pub(crate) fn open_info(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    open_window(s, Some(Section::Info));
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::open_info(s);
}

pub(crate) fn open_notifications(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    open_window(s, Some(Section::Notifications));
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::open_notifications(s);
}

pub(crate) fn open_voice(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    open_window(s, Some(Section::Voice));
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::open_voice(s);
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
fn open_window(s: &mut State, target_section: Option<Section>) {
    if rune_theme_codenomad::automation::refuse_native_activation(
        "Automation cannot activate the separate Preferences window",
    ) {
        return;
    }
    let host = &s.settings;
    if let Some((window, token, request)) = &host.window
        && Rc::strong_count(token) > 1
    {
        if let Some(section) = target_section {
            let target = providers::Target::capture(s);
            let opener = super::missions::opener_directory(s);
            let mut prefs = host.shared.borrow_mut();
            prefs.missions.capture_opener(opener, target.as_ref());
            prefs.provider_target = target;
            prefs.open_section = Some(section);
            window.focus();
            if let Some(wake) = &prefs.window_wake {
                wake();
            }
        } else {
            let mut prefs = host.shared.borrow_mut();
            request.requested.set(true);
            if request.guard_close.get() {
                window.focus();
            }
            prefs.hide_opencode();
            if let Some(wake) = &prefs.window_wake {
                wake();
            }
        }
        return;
    }
    if host.window.as_ref().is_some_and(|(_, _, request)| {
        request.reopen.borrow().is_some()
            || request.config_reopen.borrow().is_some()
            || request.palette_reopen.borrow().is_some()
    }) {
        return;
    }
    let target = providers::Target::capture(s);
    let opener = super::missions::opener_directory(s);
    {
        let mut prefs = host.shared.borrow_mut();
        prefs.missions.capture_opener(opener, target.as_ref());
        prefs.provider_target = target;
        prefs.open_section = target_section;
        prefs
            .memory
            .bind_seen(crate::workspace::native_window_store(s));
    }
    launch_preferences(s, Rc::new(view::CloseRequest::default()), None);
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(super) fn launch_preferences(
    s: &mut State,
    request: Rc<view::CloseRequest>,
    editor: Option<memory::editor::Editor>,
) {
    #[cfg(any(windows, target_os = "linux"))]
    if request.preferences_guard.borrow().is_none() {
        let Ok(guard) = crate::platform::window_restore::guard_preferences() else {
            return;
        };
        *request.preferences_guard.borrow_mut() = guard;
    }
    let host = &s.settings;
    let token = Rc::new(Cell::new(false));
    let mut state = view::Window::new(host.shared.clone(), token.clone())
        .with_close_request(request.clone(), editor)
        .with_notification_permission(notification_settings::NativePermission::new(s));
    state.focused = s.notifications.preferences_focused.clone();
    let locale = host
        .shared
        .borrow()
        .locale()
        .unwrap_or_else(strings::locale);
    let spec = strings::with_locale(locale, view::spec);
    let window = crate::platform::preferences_window(s, spec, state, view::closed, view::focus);
    s.settings.window = Some((window, token, request));
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(super) fn settle_close(shared: &RefCell<Preferences>, warn: impl FnOnce(&'static str)) {
    let mut prefs = shared.borrow_mut();
    if !prefs.flush() {
        let locale = prefs.locale().unwrap_or_else(strings::locale);
        drop(prefs);
        warn(locale);
    }
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(super) fn warn_save_failed(locale: &'static str) {
    crate::platform::preferences_save_warning(locale, view::save_warning);
}

pub(crate) fn close_request(
    s: &mut State,
    _tx: &mut rune::Tx,
) -> rune_theme_codenomad::shell::CloseResponse {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    if defer_main_exit(s, view::MainExit::Close) {
        return rune_theme_codenomad::shell::CloseResponse::Defer;
    }
    let _ = s;
    rune_theme_codenomad::shell::CloseResponse::Close
}

#[cfg(any(windows, target_os = "linux"))]
pub(crate) fn request_quit(s: &mut State, tx: &mut rune::Tx) {
    if !defer_main_exit(s, view::MainExit::Quit) {
        finish_main_exit(s, view::MainExit::Quit, tx);
    }
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(super) fn finish_main_exit(_s: &State, exit: view::MainExit, tx: &mut rune::Tx) {
    match exit {
        view::MainExit::Close => tx.close_window(),
        #[cfg(any(windows, target_os = "linux"))]
        view::MainExit::Quit => {
            if crate::platform::window_restore::guard_profile_quit() {
                tx.quit();
            } else {
                crate::platform::close_reason::clear();
                crate::platform::preferences_save_warning(
                    super::app_locale(_s),
                    view::quit_blocked,
                );
            }
        }
    }
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
fn defer_main_exit(s: &mut State, exit: view::MainExit) -> bool {
    if let Some((window, token, request)) = &s.settings.window {
        let alive = Rc::strong_count(token) > 1;
        let has_reopen = request.reopen.borrow().is_some()
            || request.config_reopen.borrow().is_some()
            || request.palette_reopen.borrow().is_some();
        let must_close = match exit {
            view::MainExit::Close => request.guard_close.get(),
            #[cfg(any(windows, target_os = "linux"))]
            view::MainExit::Quit => true,
        };
        if (alive && must_close) || has_reopen {
            if rune_theme_codenomad::automation::refuse_native_activation(
                "Close requires a decision in the separate Preferences window",
            ) {
                crate::platform::close_reason::clear();
                return true;
            }
            request.close_main_after.set(Some(exit));
            request.requested.set(true);
            if alive {
                window.focus();
                if let Some(wake) = &s.settings.shared.borrow().window_wake {
                    wake();
                }
            } else {
                let request = request.clone();
                let editor = request.reopen.borrow_mut().take();
                launch_preferences(s, request, editor);
            }
            return true;
        }
    }
    false
}

pub(crate) fn close(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    {
        use crate::platform::automation::{SETTINGS_WINDOW_ID, close_secondary};
        close_secondary(SETTINGS_WINDOW_ID);
        crate::platform::preferences_placement::closed();
        s.notifications.preferences_focused.set(false);
        s.settings.shared.borrow_mut().hide_opencode();
        settle_close(&s.settings.shared, warn_save_failed);
        if let Some((window, token, _)) = s.settings.window.take() {
            token.set(true);
            window.close();
        }
    }
    #[cfg(mobile)]
    {
        super::sync_android_unconfirmed(s);
        let mut prefs = s.settings.shared.borrow_mut();
        prefs.memory.bind_seen(None);
        prefs.hide_opencode();
    }
    #[cfg(target_arch = "wasm32")]
    let _ = s;
}

#[cfg(all(feature = "test-support", not(any(target_arch = "wasm32", mobile))))]
pub(crate) fn gallery() {
    rune::run(view::gallery_spec())
}
