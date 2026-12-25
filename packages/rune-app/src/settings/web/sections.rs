use super::super::{
    Preferences, notification_settings, opencode,
    providers::{self, Target},
    responsive::Section,
    tab_server::Slot,
};
#[cfg(target_arch = "wasm32")]
use super::PermissionRequest;
use super::{Panel, host_sections, navigation::open_remote_from_info, pairing_required};
#[cfg(target_arch = "wasm32")]
use crate::platform;
use crate::{State, strings::t};
use rune::{El, col};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
};

fn may_enter_websearch_key(s: &State) -> bool {
    !pairing_required(s)
        && s.settings
            .web
            .websearch_key_allowed(&s.settings.shared.borrow())
}

fn notification_permission() -> notification_settings::Permission {
    #[cfg(target_arch = "wasm32")]
    {
        notification_settings::web_permission()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        notification_settings::Permission::Unsupported
    }
}

fn notification_permission_refused(panel: &Panel) -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        panel.notification_permission.get() == PermissionRequest::Refused
            && notification_settings::web_permission() == notification_settings::Permission::Ask
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = panel;
        false
    }
}

fn request_notification_permission(s: &mut State) {
    #[cfg(target_arch = "wasm32")]
    {
        let panel = &s.settings.web;
        if !panel.shown
            || panel.section != Section::Notifications
            || panel.notification_permission.get() == PermissionRequest::Pending
        {
            return;
        }
        let Some(request) = platform::notifications::request_permission() else {
            return;
        };
        let state = panel.notification_permission.clone();
        state.set(PermissionRequest::Pending);
        let wake = s.wake.clone();
        wasm_bindgen_futures::spawn_local(async move {
            use notification_settings::Permission;
            let _ = wasm_bindgen_futures::JsFuture::from(request).await;
            state.set(PermissionRequest::Finished(
                notification_settings::web_permission() == Permission::Granted,
            ));
            wake();
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = s;
}

fn server_slot(s: &State, prefs: &Preferences, layers: &mut Vec<El>) -> Slot {
    let panel = &s.settings.web;
    panel.server_settings.slot(
        &s.settings.shared,
        panel.servers_support(prefs),
        layers,
        |s: &mut State| &mut s.settings.web.server_settings,
    )
}

pub(super) fn body(
    s: &State,
    prefs: &Preferences,
    system_more: bool,
    cx: &rune::Cx<State>,
    touch: bool,
    layers: &mut Vec<El>,
) -> El {
    let panel = &s.settings.web;
    let local = panel.local(prefs);
    let remote_ready = panel.remote_ready(prefs);
    match panel.section {
        Section::General => {
            let system_dark = cx.system_dark();
            let workbench_width = cx
                .window_layout_with("palette-workbench", |rect| rect[2])
                .unwrap_or(0.0);
            let actions_width = cx
                .window_layout_with("palette-actions", |rect| rect[2])
                .unwrap_or(0.0);
            let coarse = cx.touch_controls();
            panel
                .general
                .close_palette_on_slot_change(prefs.dark(system_dark));
            col()
                .full_width()
                .children(prefs.general_error().map(|error| {
                    layout::action_row()
                        .key("general-load-error")
                        .child(rune_theme_codenomad::feedback::inline_error(t(error)))
                        .child(layout::button(
                            t("sessionList.loadError.retry"),
                            !prefs.can_retry(),
                            |s: &mut State| {
                                s.settings.shared.borrow_mut().retry_general();
                            },
                        ))
                }))
                .child(panel.general.view_in(
                    &s.settings.shared,
                    system_dark,
                    system_more,
                    workbench_width,
                    actions_width,
                    coarse,
                    layers,
                    Some("embedded-preferences"),
                    |s: &mut State| &mut s.settings.web.general,
                ))
                .children(prefs.memory.visible.then(|| {
                    super::super::memory::view(
                        prefs,
                        &panel.memory_help,
                        layers,
                        |s: &mut State, desired| {
                            super::super::memory::action(
                                &mut s.settings.shared.borrow_mut(),
                                desired,
                            )
                        },
                        |s: &mut State| {
                            let paired = !pairing_required(s);
                            let panel = &mut s.settings.web;
                            (paired && panel.shown && panel.section == Section::General)
                                .then_some(&mut panel.memory_help)
                        },
                        |s: &mut State, edit| s.settings.web.memory_editor.open(edit),
                        |s: &mut State, action| {
                            super::super::memory::review_action(
                                &mut s.settings.shared.borrow_mut(),
                                action,
                            );
                        },
                    )
                }))
                .child(super::super::startup_state::view(
                    &s.settings.shared,
                    panel.general.startup_help,
                    |s: &mut State| {
                        s.settings.web.general.startup_help = !s.settings.web.general.startup_help;
                    },
                    None,
                ))
                .children(panel.behavior.view(
                    &s.settings.shared,
                    server_slot(s, prefs, layers),
                    false,
                    |s: &mut State| &mut s.settings.web.behavior,
                ))
        }
        Section::Providers => {
            let available =
                prefs.can_retry() && prefs.provider_target.as_ref().is_some_and(Target::online);
            let projects = providers::content(
                &panel.catalog,
                available,
                layers,
                |s: &mut State| &mut s.settings.web.catalog,
                may_enter_websearch_key(s).then_some(may_enter_websearch_key),
            );
            let server = server_slot(s, prefs, layers);
            col()
                .full_width()
                .separate(Space::Md)
                .child(projects)
                .children(server.page(|owner| {
                    panel.speech.sound_view(
                        owner,
                        panel.shown && panel.section == Section::Providers,
                        layers,
                        |s: &mut State| &mut s.settings.web.speech,
                    )
                }))
        }
        Section::Servers => panel.servers.view(
            &s.settings.shared,
            prefs.multi_backend() && panel.scope.servers_usable(prefs),
            panel.scope.servers_manageable(prefs),
            panel.scope.secret_entry_allowed(prefs),
            panel.scope.saved_profile_open(prefs),
            !pairing_required(s) && panel.shown && panel.section == Section::Servers,
            layers,
            |s: &mut State| &mut s.settings.web.servers,
        ),
        Section::Conversation => panel.remote.bridges_view(
            &s.settings.shared,
            // The inline panel offers no server picker: these are its own server's bridges.
            opencode::ServersSupport::Unsupported,
            layers,
            host_sections::bridges_access,
            |s: &mut State| &mut s.settings.web.remote,
        ),
        Section::Shortcuts => super::super::shortcuts::editor::view(
            &s.settings.shared,
            &panel.shortcut_filter,
            |s: &mut State| &mut s.settings.web.shortcut_filter,
            panel.recording_shortcut,
            &panel.shortcut_capture,
            |s| {
                let panel = &mut s.settings.web;
                (panel.shown && panel.section == Section::Shortcuts)
                    .then_some((&mut panel.recording_shortcut, &mut panel.shortcut_capture))
            },
        )
        .on_window_focus(|s: &mut State, focused, _| {
            if !focused {
                s.settings.web.recording_shortcut = false;
            }
        }),
        Section::Stats => super::super::stats::view(cx, &panel.stats, layers, |s: &mut State| {
            let panel = &mut s.settings.web;
            (panel.shown && panel.section == Section::Stats).then_some(&mut panel.stats)
        }),
        Section::SideCars => panel.sidecars.target_view(
            &s.settings.shared,
            panel.servers_support(prefs),
            layers,
            local,
            panel.scope.sidecars_allowed(prefs),
            |s: &mut State| &mut s.settings.web.sidecars,
        ),
        Section::Missions => {
            let server = server_slot(s, prefs, layers);
            col()
                .full_width()
                .separate(Space::Md)
                .children(server.page(|owner| {
                    panel.missions.view(
                        owner,
                        panel.shown && panel.section == Section::Missions,
                        layers,
                        |s: &mut State| {
                            let paired = !pairing_required(s);
                            let panel = &mut s.settings.web;
                            (paired && panel.shown && panel.section == Section::Missions)
                                .then_some(&mut panel.missions)
                        },
                        |s: &mut State| s.settings.web.missions.model_search(),
                        Some(|s: &mut State, _| crate::settings::open_providers(s)),
                    )
                }))
        }
        Section::Voice => {
            let server = server_slot(s, prefs, layers);
            col()
                .full_width()
                .separate(Space::Md)
                .children(server.page(|owner| {
                    panel.speech.view(
                        owner,
                        &s.settings.shared,
                        panel.shown && panel.section == Section::Voice,
                        layers,
                        |s: &mut State| &mut s.settings.web.speech,
                        |s: &mut State, _| crate::settings::open_providers(s),
                    )
                }))
        }
        Section::Notifications => col()
            .full_width()
            .separate(Space::Sm)
            .child(notification_settings::view(
                &s.settings.shared,
                notification_permission(),
                panel.notification_info,
                (!touch).then_some(&panel.notification_sweep),
                |s: &mut State, dest| {
                    let open = &mut s.settings.web.notification_info;
                    *open = (*open != Some(dest)).then_some(dest);
                },
                request_notification_permission,
            ))
            .children(notification_permission_refused(panel).then(|| {
                rune_theme_codenomad::feedback::inline_error(t(
                    "settings.notifications.messages.permissionNotGranted",
                ))
            }))
            .children(panel.push.view(notification_permission())),
        Section::OpenCode => host_sections::opencode_view(s, prefs, layers),
        Section::Remote if panel.can_open_section(prefs, Section::Remote) => {
            host_sections::remote_view(s, prefs, remote_ready, layers)
        }
        Section::ConfigFiles => host_sections::config_files_view(s, prefs, layers),
        Section::Advanced => {
            let server = server_slot(s, prefs, layers);
            col().full_width().children(super::super::advanced::page(
                &s.settings.shared,
                server,
                false,
                panel.advanced_help,
                |s: &mut State, choice| {
                    let help = &mut s.settings.web.advanced_help;
                    *help = (*help != Some(choice)).then_some(choice);
                },
                |owner| {
                    panel
                        .environment
                        .view(&owner.borrow(), owner, |s: &mut State| {
                            &mut s.settings.web.environment
                        })
                },
            ))
        }
        Section::Info => panel.info.view(
            &s.settings.shared,
            layers,
            |s: &mut State| {
                let paired = !pairing_required(s);
                let panel = &mut s.settings.web;
                (paired && panel.shown && panel.section == Section::Info).then_some(&mut panel.info)
            },
            remote_ready.then_some(open_remote_from_info),
        ),
        Section::Remote => rune::el(),
    }
}
