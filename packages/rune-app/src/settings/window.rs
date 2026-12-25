#[cfg(any(target_arch = "wasm32", mobile))]
use super::web;
use super::{
    Preferences, ServerOwner,
    opencode::remote::ServerPicker,
    responsive::{PaletteSection, Section},
};
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use super::{memory, notification_settings, providers, view};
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

pub(crate) fn is_preferences_open(s: &State) -> bool {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    return is_open(s);
    #[cfg(any(target_arch = "wasm32", mobile))]
    return s.settings.web.shown();
}

pub(crate) fn entries(s: &State, touch: bool, skip_tab: bool) -> impl IntoIterator<Item = El> {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    return [rune_theme_codenomad::tabs::BarAction::Settings
        .disclosure(touch, strings::t("settings.title"), is_open(s), open)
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

fn attested_host_backend(backend: &crate::backend::Backend) -> bool {
    !backend.client.relayed()
        && !backend.client.server_identity_mismatch()
        && backend
            .client
            .server_identity()
            .is_some_and(|id| !id.trim().is_empty())
        && ServerOwner::backend_verified(backend)
}

fn host_palette_section_supported(s: &State, prefs: &Preferences, section: Section) -> bool {
    if !prefs.can_retry() || prefs.transport_lost() {
        return false;
    }
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    if s.settings.web.host_section_blocked(prefs, section) {
        return false;
    }
    let Some(launcher) = s.screen.launcher() else {
        return false;
    };
    let Some(host) = launcher.host() else {
        return false;
    };
    let Some(owner) = prefs.backend.as_ref() else {
        return false;
    };
    if launcher
        .connection
        .as_ref()
        .is_some_and(|conn| conn.client.same_connection(&host.client))
        && (launcher.authentication_required || launcher.password_required)
    {
        return false;
    }
    if !attested_host_backend(host)
        || !attested_host_backend(owner)
        || !host.client.same_connection(&owner.client)
        || host.client_id != owner.client_id
        || host.base != owner.base
        || host.client.server_identity() != owner.client.server_identity()
        || launcher
            .host_server_id()
            .is_some_and(|id| owner.client.server_identity() != Some(id))
    {
        return false;
    }
    match section {
        Section::Servers => {
            prefs.multi_backend()
                && launcher
                    .host_version_meta()
                    .is_some_and(|meta| meta.allows_servers())
        }
        Section::ConfigFiles => owner.client.supports("config-files"),
        _ => false,
    }
}

pub(crate) fn can_open_palette_section(s: &State, section: PaletteSection) -> bool {
    #[cfg(any(target_arch = "wasm32", mobile))]
    if s.settings.web.is_closing() || web::pairing_required(s) {
        return false;
    }
    let prefs = s.settings.shared.borrow();
    match section.section() {
        Section::Stats => super::stats::supported_in_state(s, &prefs),
        Section::Servers | Section::ConfigFiles => {
            host_palette_section_supported(s, &prefs, section.section())
        }
        _ => true,
    }
}

pub(crate) fn open_palette_section(s: &mut State, section: PaletteSection) {
    if can_open_palette_section(s, section) {
        open_section(s, section.section());
    }
}

pub(super) fn open_section(s: &mut State, section: Section) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    open_window(s, Some(section));
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::open_section(s, section);
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
fn open(s: &mut State) {
    s.shell.leave_project();
    open_window(s, None);
}

pub(crate) fn open_preferences(s: &mut State) {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    open(s);
    #[cfg(any(target_arch = "wasm32", mobile))]
    web::open(s);
}

pub(crate) fn open_providers(s: &mut State) {
    open_section(s, Section::Providers);
}

pub(crate) fn open_remote(s: &mut State) {
    open_section(s, Section::Remote);
}

pub(crate) fn open_sidecars(s: &mut State) {
    open_for_project(
        s,
        Section::SideCars,
        <super::sidecars::SideCarsSection as ServerPicker>::KEY,
    );
}

/// Remote Access of the server the project is on.
pub(crate) fn open_project_remote(s: &mut State) {
    // A browser or a phone shows its own server's Remote Access, without a choice of server.
    if cfg!(any(target_arch = "wasm32", mobile)) {
        open_remote(s);
    } else {
        open_for_project(
            s,
            Section::Remote,
            <super::remote::Remote as ServerPicker>::KEY,
        );
    }
}

/// A page asked about the tab's server shows it, whatever was picked there.
fn open_for_project(s: &mut State, section: Section, picker: &str) {
    s.settings.shared.borrow_mut().server_choices.forget(picker);
    open_section(s, section);
}

pub(crate) fn open_opencode(s: &mut State) {
    open_section(s, Section::OpenCode);
}

pub(crate) fn open_info(s: &mut State) {
    open_section(s, Section::Info);
}

pub(crate) fn open_notifications(s: &mut State) {
    open_section(s, Section::Notifications);
}

pub(crate) fn open_voice(s: &mut State) {
    open_section(s, Section::Voice);
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
fn open_window(s: &mut State, target_section: Option<Section>) {
    let host = &s.settings;
    if let Some((window, token, request)) = &host.window
        && Rc::strong_count(token) > 1
    {
        if let Some(section) = target_section {
            super::tab_server::opened(s);
            let target = providers::Target::capture(s);
            let opener = super::missions::opener_directory(s);
            let mut prefs = host.shared.borrow_mut();
            prefs.missions.capture_opener(opener, target.as_ref());
            prefs.provider_target = target;
            if prefs.memory.visible {
                prefs.show_memory(true);
            }
            prefs.open_section = Some(section);
            window.focus();
            if let Some(wake) = &prefs.window_wake {
                wake();
            }
        } else {
            let mut prefs = host.shared.borrow_mut();
            prefs.open_section = None;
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
    if host
        .window
        .as_ref()
        .is_some_and(|(_, _, request)| request.has_reopen())
    {
        return;
    }
    super::tab_server::opened(s);
    let target = providers::Target::capture(s);
    let opener = super::missions::opener_directory(s);
    {
        let mut prefs = host.shared.borrow_mut();
        prefs.missions.capture_opener(opener, target.as_ref());
        prefs.provider_target = target;
        prefs.open_section = target_section;
        prefs
            .memory
            .bind_seen(s.workspace.as_ref().and_then(|ui| ui.native_window_store()));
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
pub(super) fn settle_close(
    shared: &RefCell<Preferences>,
    unconfirmed: bool,
    warn: impl FnOnce(&'static str),
) {
    let mut prefs = shared.borrow_mut();
    if !prefs.flush() || unconfirmed {
        let locale = prefs.locale().unwrap_or_else(strings::locale);
        drop(prefs);
        warn(locale);
    }
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(super) fn warn_save_failed(locale: &'static str) {
    crate::platform::preferences_save_warning(locale, view::save_warning);
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
pub(crate) fn titlebar_menu_hooks() -> crate::platform::titlebar::MenuHooks {
    crate::platform::titlebar::MenuHooks {
        app_locale: super::app_locale,
        refresh_settings: super::refresh,
        shortcut_label: super::shortcut_label,
        show_timeline: super::show_timeline,
        toggle_message_timeline: super::toggle_message_timeline,
        open_info,
        #[cfg(any(windows, target_os = "linux"))]
        request_quit,
        request_quit_completely,
    }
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
fn request_quit(s: &mut State, tx: &mut rune::Tx) {
    if !defer_main_exit(s, view::MainExit::Quit) {
        finish_main_exit(s, view::MainExit::Quit, tx);
    }
}

#[cfg(any(windows, target_os = "macos", target_os = "linux"))]
fn request_quit_completely(s: &mut State, tx: &mut rune::Tx) {
    if !defer_main_exit(s, view::MainExit::QuitCompletely) {
        finish_main_exit(s, view::MainExit::QuitCompletely, tx);
    }
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
fn local_session_cookie(s: &State) -> Option<String> {
    let launcher = s.screen.launcher()?;
    if !launcher.local_connection() {
        return None;
    }
    let backend = launcher.connection.as_ref()?;
    let data_dir = crate::platform::data_profiles::active()
        .ok()
        .and_then(|p| p.config_file.parent().map(std::path::Path::to_path_buf))?;
    let cookie_name = crate::host::runtime::read_verified(&data_dir)
        .map_or_else(|| "codenomad_session".to_owned(), |r| r.cookie_name);
    let sid = backend.session_cookie(&cookie_name)?;
    Some(format!("{cookie_name}={sid}"))
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(super) fn finish_main_exit(s: &State, exit: view::MainExit, tx: &mut rune::Tx) {
    match exit {
        view::MainExit::Close => tx.close_window(),
        #[cfg(any(windows, target_os = "linux"))]
        view::MainExit::Quit => {
            if crate::platform::window_restore::guard_profile_quit() {
                tx.quit();
            } else {
                crate::platform::close_reason::clear();
                crate::platform::preferences_save_warning(super::app_locale(s), view::quit_blocked);
            }
        }
        view::MainExit::QuitCompletely => {
            #[cfg(any(windows, target_os = "linux"))]
            if !crate::platform::window_restore::guard_profile_quit() {
                crate::platform::close_reason::clear();
                crate::platform::preferences_save_warning(super::app_locale(s), view::quit_blocked);
                return;
            }
            crate::platform::request_daemon_shutdown_on_exit(local_session_cookie(s));
            tx.quit();
        }
    }
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
fn defer_main_exit(s: &mut State, exit: view::MainExit) -> bool {
    if let Some((window, token, request)) = &s.settings.window {
        let alive = Rc::strong_count(token) > 1;
        let has_reopen = request.has_reopen();
        let must_close = match exit {
            view::MainExit::Close => request.guard_close.get(),
            #[cfg(any(windows, target_os = "linux"))]
            view::MainExit::Quit => true,
            view::MainExit::QuitCompletely => true,
        };
        if (alive && must_close) || has_reopen {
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
        {
            let mut prefs = s.settings.shared.borrow_mut();
            prefs.open_section = None;
            prefs.hide_opencode();
        }
        settle_close(&s.settings.shared, false, warn_save_failed);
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
