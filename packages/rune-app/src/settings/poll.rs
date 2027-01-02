use super::accessors::{sync_window_filter, window_filter_from_shared};
#[cfg(mobile)]
use super::android_unconfirmed::poll_android_unconfirmed_startup;
use super::appearance;
use super::catalogue_sync::poll_provider_catalogue;
use super::connection::{conversation_stream_clients_for, has_conversation_stream_for};
#[cfg(any(target_arch = "wasm32", mobile))]
use super::web;
#[cfg(target_arch = "wasm32")]
use super::web_contrast;
#[cfg(not(any(target_arch = "wasm32", mobile)))]
use super::window;
use super::{ServerOwner, TranscriptRow, preferences, startup_state};
#[cfg(not(target_arch = "wasm32"))]
use crate::backend::Backend;
use crate::{State, strings};

pub(crate) fn poll(s: &mut State, tx: &mut rune::Tx) -> bool {
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    if let Some(exit) = s
        .settings
        .window
        .as_ref()
        .and_then(|(_, _, request)| request.close_main_now.take())
    {
        window::finish_main_exit(s, exit, tx);
        return true;
    }
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    if let Some((request, editor)) = s.settings.window.as_ref().and_then(|(_, _, request)| {
        request
            .has_reopen()
            .then(|| (request.clone(), request.reopen.borrow_mut().take()))
    }) {
        window::launch_preferences(s, request, editor);
    }
    let mut shared = s.settings.shared.borrow_mut();
    #[cfg(not(target_arch = "wasm32"))]
    shared.set_ui_zoom(s.ui_zoom);
    if shared.main_wake.is_none() {
        shared.main_wake = Some(s.wake.clone());
        #[cfg(target_arch = "wasm32")]
        {
            s.settings.contrast = web_contrast::Watch::new(s.wake.clone());
        }
    }
    let bound = s.screen.launcher().is_some_and(|launcher| {
        shared.own_server = launcher.has_local_host();
        shared.bind(launcher.host().cloned())
    });
    let expired_backend = shared.observe_authentication_backend();
    let expired_sidecar_owner = expired_backend.as_ref().map(|b| b.client_id.clone());
    let mut expired = false;
    let mut unbind_expired_client: Option<codenomad_client::http::Http> = None;
    let mut renewing = false;
    #[cfg(not(target_arch = "wasm32"))]
    let mut direct_auth_expired: Option<Backend> = None;
    #[cfg(not(target_arch = "wasm32"))]
    let mut home_auth_expired: Option<Backend> = None;
    if let Some(expired_backend) = expired_backend {
        unbind_expired_client = Some(expired_backend.client.clone());
        let pin_mismatch = expired_backend.client.tls_pin_mismatch();
        if let Some(launcher) = s.screen.launcher_mut() {
            if launcher
                .connection
                .as_ref()
                .is_some_and(|c| c.client.same_connection(&expired_backend.client))
            {
                expired = true;
                launcher.authentication_required = true;
                #[cfg(not(target_arch = "wasm32"))]
                if expired_backend.client.is_paired_device() {
                    launcher.error = Some(launcher.paired_authentication_error(pin_mismatch));
                }
                renewing = !pin_mismatch && launcher.start_managed_renewal(&expired_backend);
            } else if launcher.saved_server.is_some()
                && launcher
                    .host()
                    .is_some_and(|h| h.client.same_connection(&expired_backend.client))
            {
                // Recover home server A in place without touching saved server B's connection
                // or active project.
                #[cfg(not(target_arch = "wasm32"))]
                {
                    if expired_backend.client.is_paired_device() {
                        launcher.paired_authentication_error(pin_mismatch);
                    }
                    home_auth_expired = Some(expired_backend);
                }
            }
        } else {
            expired = true;
            #[cfg(not(target_arch = "wasm32"))]
            {
                direct_auth_expired = Some(expired_backend);
            }
        }
        if expired {
            s.phase = if renewing {
                crate::Phase::Reconnecting
            } else {
                crate::Phase::Failed
            };
            s.workspace_open.cancel();
            s.command_palette.dismiss();
            s.tab_rename.dismiss();
            s.temporary.cancel_for_auth();
            s.blank_cleanup.cancel();
        }
    }
    poll_provider_catalogue(s, &mut shared, bound);
    let stream_clients = shared
        .backend
        .as_ref()
        .map(|b| conversation_stream_clients_for(s, b))
        .unwrap_or_default();
    shared.observe_conversation_clients(&stream_clients);
    let same_conn_stream = shared
        .backend
        .as_ref()
        .is_some_and(|b| has_conversation_stream_for(s, b));
    let launcher_auth_blocks_settings = s.screen.launcher().is_some_and(|launcher| {
        launcher.authentication_required
            && shared.backend.as_ref().is_none_or(|bound| {
                launcher
                    .connection
                    .as_ref()
                    .is_some_and(|conn| conn.client.same_connection(&bound.client))
            })
    });
    let mission_project = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.mission_observation_project(s))
        .filter(|_| {
            s.screen
                .launcher()
                .and_then(|l| l.connection.as_ref())
                .zip(shared.backend.as_ref())
                .is_some_and(|(conn, bound)| conn.client.same_connection(&bound.client))
        });
    let keep_sidecar_watch = s.preview.sidecar_owner().is_some_and(|owner| {
        shared
            .backend
            .as_ref()
            .is_some_and(|b| b.client_id == owner)
            && !stream_clients.iter().any(|(id, _)| id == owner)
    });
    if launcher_auth_blocks_settings {
        shared.unwatch();
    } else if let Some(project) = mission_project {
        shared.watch_project(Some(project), &s.wake);
    } else if same_conn_stream && !keep_sidecar_watch {
        shared.unwatch();
    } else {
        shared.watch(&s.wake);
    }
    #[cfg(not(target_arch = "wasm32"))]
    let home_reopen_available = s.direct_authentication.can_reopen_home_server();
    #[cfg(target_arch = "wasm32")]
    let home_reopen_available = false;
    let home_reopen_changed = shared.set_home_auth_reopen_available(home_reopen_available);
    let reopen_home_auth = shared.take_home_auth_reopen_requested();
    #[cfg(mobile)]
    let drain_active = s.settings.web.is_closing();
    #[cfg(not(mobile))]
    let drain_active = false;
    let preferences_changed = if drain_active {
        bound | home_reopen_changed
    } else {
        bound | home_reopen_changed | shared.poll()
    };
    let saved_approval = s.screen.launcher().and_then(|launcher| {
        launcher.saved_server.as_ref().map(|selected| {
            (
                selected.profile.name.as_str(),
                launcher.connection.as_ref(),
                !launcher.authentication_required,
            )
        })
    });
    let home = shared.backend.clone();
    let (approval_name, approval_backend, target_online) =
        saved_approval.map_or((None, home.as_ref(), true), |(name, backend, online)| {
            (
                Some(name),
                backend,
                online && backend.is_some_and(ServerOwner::backend_verified),
            )
        });
    let approval_online = target_online && shared.can_retry() && !shared.transport_lost();
    let (approval_changed, notice) =
        shared
            .device_approval
            .poll(approval_backend, approval_name, approval_online, &s.wake);
    let approval_name = notice.then(|| approval_name.map(str::to_owned)).flatten();
    let preferences_changed = preferences_changed | approval_changed;
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    let settings_open = s.settings.window.is_some();
    #[cfg(any(target_arch = "wasm32", mobile))]
    let settings_open = s.settings.web.shown();
    let browsing = s.shell.new_instance_launcher.is_open(&s.input_scope)
        || (s.launcher_replaces_project()
            && !(s.preview.active_sidecar.is_some()
                && s.workspace
                    .as_ref()
                    .is_none_or(|ui| ui.allows_active_sidecar()))
            && s.screen
                .launcher()
                .is_some_and(|l| l.saved_server.is_none()));
    let sidecar_demand = shared.sidecars_backend().is_some()
        && (settings_open
            || browsing
            || s.workspace
                .as_ref()
                .is_some_and(|ui| ui.sidecar_tab_active()));
    // A service can start or stop without any edit to its registration.
    let managed = settings_open && shared.showing_sidecars() && shared.managed_backend().is_some();
    if (browsing && sidecar_demand || managed) && !shared.transport_lost() {
        let now = codenomad_client::runtime::Instant::now();
        let next = s.settings.sidecar_refresh.get_or_insert(now);
        if now >= *next {
            if browsing
                && sidecar_demand
                && !shared.sidecars.loading()
                && !shared.sidecars.mutation_blocked()
            {
                let backend = shared.sidecars_backend().cloned();
                shared
                    .sidecars
                    .ensure_loaded(backend.as_ref(), Some(&s.wake), true);
            }
            if managed
                && !shared.managed_sidecars().loading()
                && !shared.managed_sidecars().mutation_blocked()
            {
                let backend = shared.managed_backend().cloned();
                let wake = shared.window_wake.clone().unwrap_or_else(|| s.wake.clone());
                shared
                    .managed_sidecars_mut()
                    .ensure_loaded(backend.as_ref(), Some(&wake), true);
            }
            *next = now + std::time::Duration::from_secs(5);
        }
        tx.wake_after(next.saturating_duration_since(now));
    } else {
        s.settings.sidecar_refresh = None;
    }
    let sidecar_support_changed =
        s.settings
            .sidecar_host_support
            .poll(&shared, &s.wake, sidecar_demand);
    if preferences_changed && let Some(wake) = &shared.window_wake {
        wake();
    }
    let locale = shared.locale().unwrap_or_else(strings::locale);
    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    appearance::sync_non_desktop_locale(s, locale);
    let fonts = shared.resolved_font_families();
    let display = Some((
        [locale, shared.mode(), shared.contrast()],
        shared.palette_display_signature(false),
        shared.palette_display_signature(true),
        appearance::awaiting_appearance(s, &shared),
        shared.show_timeline(),
        shared.transcript_ready(),
    ));
    let mut rows = TranscriptRow::all();
    let transcript = Some(std::array::from_fn(|_| {
        shared.transcript_mode(rows.next().unwrap(), false)
    }));
    let transcript_changed = s.settings.last_transcript != transcript;
    let keep_passage = transcript_changed && s.settings.last_transcript.is_some();
    if transcript_changed {
        s.settings.last_transcript = transcript;
        s.revision += 1;
    }
    let timeline_mask = Some(shared.timeline_mask());
    let timeline_changed = s.settings.last_timeline_mask != timeline_mask;
    if timeline_changed {
        s.settings.last_timeline_mask = timeline_mask;
    }
    let window_filter = window_filter_from_shared(&shared);
    let window_filter_changed = s
        .settings
        .last_window_filter
        .as_ref()
        .is_some_and(|prev| prev != &window_filter);
    s.settings.last_window_filter = Some(window_filter);
    #[cfg(target_arch = "wasm32")]
    let contrast_changed = {
        let more = s
            .settings
            .contrast
            .as_ref()
            .is_some_and(web_contrast::Watch::more);
        std::mem::replace(&mut s.settings.last_contrast, more) != more
    };
    #[cfg(not(target_arch = "wasm32"))]
    let contrast_changed = false;
    #[cfg(any(target_arch = "wasm32", mobile))]
    let changed = {
        let paired = !web::pairing_required(s);
        #[cfg(mobile)]
        s.settings
            .web
            .sync_mobile_notification_permission(s.notifications.native.is_some());
        contrast_changed
            | s.settings.web.poll(&mut shared, &s.wake, paired)
            | (s.settings.web.shown() && preferences_changed)
    };
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    let changed = contrast_changed | {
        let open = window::is_open(s);
        std::mem::replace(&mut s.settings.last_window_open, open) != open
    };
    let revision_changed =
        shared.revision != std::mem::replace(&mut s.settings.last_revision, shared.revision);
    let (reconnected, missions) = shared.mission_changes();
    let locale = shared.locale().unwrap_or_else(strings::locale);
    let regional = Some(shared.use_system_regional_settings());
    let format_override = shared.format_locale_override();
    let regional_changed = s.settings.last_regional != regional;
    let regional_switched = regional_changed && s.settings.last_regional.is_some();
    if regional_changed {
        s.settings.last_regional = regional;
        if regional_switched {
            s.revision += 1;
        }
    }
    let notify_failure = shared.take_notification_failure();
    let split_diff = shared.general_toggle(preferences::behavior::GeneralToggle::DiffViewMode);
    let update = shared.notification_update.take();
    let startup_notice = shared.startup.take_notice();
    let sidecar_preview_events = shared.take_sidecar_preview_events();
    let sidecars_changed = !sidecar_preview_events.is_empty();
    drop(shared);
    let pictures_unbound = unbind_expired_client
        .is_some_and(|client| super::revoke_pictures_for_connection(s, &client));
    sync_window_filter(s);
    let apply_sidecar_events = s.settings.hooks.apply_sidecar_preview_events;
    apply_sidecar_events(s, expired_sidecar_owner, sidecar_preview_events, tx);
    #[cfg(mobile)]
    let previous_exit_unconfirmed = poll_android_unconfirmed_startup(s, locale);
    #[cfg(not(mobile))]
    let previous_exit_unconfirmed = false;
    #[cfg(any(target_arch = "wasm32", mobile, test))]
    let hidden_sidecar_failure = s.settings.web.take_sidecar_hidden_failure();
    #[cfg(not(any(target_arch = "wasm32", mobile, test)))]
    let hidden_sidecar_failure: Option<String> = None;
    let diff_changed = s.tool_diff_preferences.sync_default_into(
        &mut s.transcript_display,
        &mut s.revision,
        split_diff,
    );
    let startup_changed = startup_state::StartupState::poll_main(s);
    let startup_notice =
        startup_notice.or_else(|| s.settings.shared.borrow_mut().startup.take_notice());
    strings::with_locales(locale, format_override, || {
        use super::notification_routing::Category;
        let emit_outcome =
            |s: &mut State, category, title: Option<String>, body: String, error: bool| {
                if let Some(source) = super::notification_source(s) {
                    s.notifications
                        .enqueue_outcome(source, category, title, body, error);
                }
            };
        if notice && let Some(backend) = home {
            let label = strings::t("remoteControl.approval.title");
            s.notifications.enqueue_outcome(
                backend,
                Category::Settings,
                None,
                approval_name
                    .as_ref()
                    .map_or_else(|| label.to_owned(), |name| format!("{label} · {name}")),
                false,
            );
        }
        if notify_failure {
            emit_outcome(
                s,
                Category::Settings,
                None,
                strings::t("settings.preferenceSaveFailed").into(),
                true,
            );
        }
        if let Some(message) = hidden_sidecar_failure {
            emit_outcome(s, Category::Settings, None, message, true);
        }
        if let Some((key, failed)) = startup_notice {
            emit_outcome(s, Category::Settings, None, strings::t(key).into(), failed);
        }
        if let Some(version) = update {
            emit_outcome(
                s,
                Category::Updates,
                Some(strings::t("releases.devUpdateAvailable.title").into()),
                strings::t("settings.opencode.update.available").replace("{version}", &version),
                false,
            );
        }
    });
    #[cfg(not(target_arch = "wasm32"))]
    if reopen_home_auth {
        let managed_rx = s
            .direct_authentication
            .needs_managed_home_renewal()
            .then(|| s.screen.launcher().and_then(|l| l.renew_managed_host()))
            .flatten();
        s.direct_authentication
            .reopen_home_server(managed_rx, &s.wake);
        #[cfg(not(mobile))]
        if let Some(opener) = &s.settings.opener {
            opener.focus();
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = reopen_home_auth;
    if expired {
        if !renewing {
            s.show_launcher();
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(expired_backend) = direct_auth_expired
            && !s.direct_authentication.active()
        {
            let expire = s.settings.hooks.expire_direct_authentication;
            expire(
                s,
                codenomad_client::transport::Authentication {
                    backend: expired_backend,
                    confirmed: true,
                },
            );
        }
        if let Some(ui) = &mut s.workspace {
            ui.suspend_missions();
        }
    } else {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(expired_backend) = home_auth_expired
            && let Some(launcher) = s.screen.launcher()
            && launcher.saved_server.is_some()
        {
            s.direct_authentication.expired_home_server(
                expired_backend,
                || launcher.renew_managed_host(),
                &s.wake,
            );
        }
        if window_filter_changed {
            let refresh_chat = s.settings.hooks.refresh_chat_for_filter_change;
            refresh_chat(s);
        }
        if keep_passage || diff_changed {
            s.transcript_display.keep_passage(s, tx);
        }
        if let Some(dispatch) = s.workspace.as_ref().map(|ui| ui.mission_event_hook()) {
            if reconnected {
                dispatch(s, None);
            }
            for event in &missions {
                dispatch(s, Some(event));
            }
        }
    }
    let filters_changed =
        preferences_changed && s.settings.transcript_filters.is_open(&s.input_scope);
    let fonts_changed = s.settings.last_fonts.as_ref() != Some(&fonts);
    if fonts_changed {
        tx.set_font_families(fonts.0.clone(), fonts.1.clone());
        s.settings.last_fonts = Some(fonts);
    }
    let display_changed = s.settings.last_display != display;
    s.settings.last_display = display;
    preferences_changed
        | revision_changed
        | sidecars_changed
        | sidecar_support_changed
        | changed
        | startup_changed
        | expired
        | pictures_unbound
        | filters_changed
        | transcript_changed
        | timeline_changed
        | diff_changed
        | display_changed
        | regional_changed
        | fonts_changed
        | previous_exit_unconfirmed
}
