use super::{
    Cx, El, Layout, Preferences, Section, Window, chrome, col, general, layout,
    notification_settings, opencode, providers, t,
};
use crate::settings::tab_server::Slot;
use rune_theme_codenomad::Space;

fn server_slot(s: &Window, prefs: &Preferences, layers: &mut Vec<El>) -> Slot {
    s.server_settings.slot(
        &s.shared,
        s.servers_support(prefs),
        layers,
        |s: &mut Window| &mut *s.server_settings,
    )
}

pub(super) fn content(
    s: &Window,
    cx: &Cx<Window>,
    prefs: &Preferences,
    system_dark: bool,
    system_more: bool,
    touch: bool,
    initial_connecting: bool,
    layers: &mut Vec<El>,
) -> (&'static str, El) {
    match s.section {
        Section::Shortcuts => (
            "hotkeys",
            super::super::shortcuts::editor::view(
                &s.shared,
                &s.shortcut_filter,
                |s: &mut Window| &mut *s.shortcut_filter,
                s.recording_shortcut,
                &s.shortcut_capture,
                |s| {
                    (s.section == Section::Shortcuts && !s.closing && s.confirm_close.is_none())
                        .then_some((&mut s.recording_shortcut, &mut s.shortcut_capture))
                },
            ),
        ),
        Section::OpenCode => {
            let wake = prefs.window_wake.clone();
            let servers_support = s.servers_support(prefs);
            let selector = opencode::server_selector_view(
                &s.opencode,
                prefs,
                servers_support,
                &s.shared,
                layers,
                |s: &mut Window| &mut *s.opencode,
            );
            let mut body = col().full_width().children(selector);
            if s.opencode.is_local() || s.opencode.remote_ready() {
                let is_local = s.opencode.is_local();
                let logs_action = opencode::logs_action_view(
                    &s.opencode,
                    prefs,
                    &s.shared,
                    wake.clone(),
                    layers,
                    |s: &mut Window| &mut *s.opencode,
                );
                body = body.child(opencode::view(
                    &s.opencode,
                    prefs,
                    Window::start_opencode_install,
                    |s: &mut Window| s.check_opencode(Some(true)),
                    |s| &mut *s.opencode,
                ));
                if is_local {
                    body = body.child(opencode::executable_view(
                        &s.opencode,
                        prefs,
                        &s.shared,
                        wake.clone(),
                        |s: &mut Window| &mut *s.opencode,
                    ));
                }
                body = body
                    .child(opencode::login_start_view(
                        &s.opencode,
                        prefs,
                        &s.shared,
                        wake,
                        |s: &mut Window| &mut *s.opencode,
                    ))
                    .child(if is_local {
                        s.logging
                            .view(&s.shared, layers, logs_action, |s: &mut Window| {
                                &mut *s.logging
                            })
                    } else {
                        chrome::card(logs_action).key("opencode-logs-card")
                    });
            } else {
                body = body.child(opencode::remote_status_view(
                    &s.opencode,
                    prefs,
                    |s: &mut Window| &mut *s.opencode,
                ));
            }
            ("opencode", body)
        }
        Section::Conversation => (
            "conversation",
            s.remote.bridges_view(
                &s.shared,
                s.servers_support(prefs),
                layers,
                |s: &mut Window| {
                    (s.section == Section::Conversation && !s.closing && s.confirm_close.is_none())
                        .then_some(&mut *s.remote)
                },
                |s: &mut Window| &mut *s.remote,
            ),
        ),
        Section::General => (
            "general",
            general::view(s, cx, prefs, system_dark, system_more, layers),
        ),
        Section::Notifications => (
            "notifications",
            notification_settings::view(
                &s.shared,
                s.notification_permission.value,
                s.notification_info,
                (!touch).then_some(&s.notification_sweep),
                |s: &mut Window, dest| {
                    s.notification_info = (s.notification_info != Some(dest)).then_some(dest);
                },
                |s: &mut Window| {
                    let wake = s.shared.borrow().window_wake.clone();
                    s.notification_permission.request(wake.as_ref());
                },
            ),
        ),
        Section::Voice => {
            let server = server_slot(s, prefs, layers);
            (
                "voice",
                col()
                    .full_width()
                    .separate(Space::Md)
                    .children(server.page(|owner| {
                        s.speech.view(
                            owner,
                            &s.shared,
                            !s.closing && s.confirm_close.is_none(),
                            layers,
                            |s: &mut Window| &mut *s.speech,
                            |s: &mut Window, tx| {
                                s.select_nav_section(Section::Providers.nav_key(), Some(tx));
                            },
                        )
                    })),
            )
        }
        Section::Providers => {
            let projects = providers::view(
                s,
                prefs.can_retry()
                    && prefs
                        .provider_target
                        .as_ref()
                        .is_some_and(providers::Target::online),
                layers,
            );
            let server = server_slot(s, prefs, layers);
            (
                "providers",
                col()
                    .full_width()
                    .separate(Space::Md)
                    .child(projects)
                    // The server's own configuration: no project is needed.
                    .children(server.page(|owner| {
                        s.speech.sound_view(
                            owner,
                            !s.closing && s.confirm_close.is_none(),
                            layers,
                            |s: &mut Window| &mut *s.speech,
                        )
                    })),
            )
        }
        Section::Missions => {
            let server = server_slot(s, prefs, layers);
            (
                "missions",
                col()
                    .full_width()
                    .separate(Space::Md)
                    .children(server.page(|owner| {
                        s.missions.view(
                            owner,
                            !s.closing && s.confirm_close.is_none(),
                            layers,
                            |s: &mut Window| {
                                (s.section == Section::Missions
                                    && !s.closing
                                    && s.confirm_close.is_none())
                                .then_some(&mut *s.missions)
                            },
                            |s: &mut Window| s.missions.model_search(),
                            Some(|s: &mut Window, _| {
                                s.apply_requested_section(Section::Providers);
                            }),
                        )
                    })),
            )
        }
        Section::Servers => (
            "servers",
            s.servers.view(
                &s.shared,
                s.servers_usable(prefs),
                s.host_support.servers_manageable(prefs),
                s.host_support.secret_entry_allowed(prefs),
                s.host_support.saved_profile_open(prefs),
                s.section == Section::Servers && !s.closing && s.confirm_close.is_none(),
                layers,
                |s: &mut Window| &mut *s.servers,
            ),
        ),
        Section::Stats => (
            "stats",
            super::super::stats::view(cx, &s.stats, layers, |s: &mut Window| {
                (s.section == Section::Stats && !s.closing && s.confirm_close.is_none())
                    .then_some(&mut *s.stats)
            }),
        ),
        Section::SideCars => (
            "sidecars",
            s.sidecars.target_view(
                &s.shared,
                s.servers_support(prefs),
                layers,
                s.host_support.is_local(prefs),
                s.host_support.sidecars_allowed(prefs),
                |s: &mut Window| &mut *s.sidecars,
            ),
        ),
        Section::Remote => (
            "remote",
            s.remote.view_with_servers(
                &s.shared,
                s.servers_support(prefs),
                layers,
                |s: &mut Window| {
                    (s.section == Section::Remote && !s.closing && s.confirm_close.is_none())
                        .then_some(&mut *s.remote)
                },
                |s: &mut Window| &mut *s.remote,
            ),
        ),
        Section::ConfigFiles => (
            "config-files",
            if s.host_support.config_files(prefs) {
                s.config_files.view_with_servers(
                    s.servers_support(prefs),
                    layers,
                    &s.shared,
                    |s: &mut Window| &mut *s.config_files,
                )
            } else if initial_connecting {
                rune_theme_codenomad::loading::status(t("rune.loading"))
            } else if prefs.transport_lost()
                || !prefs.can_retry()
                || prefs
                    .backend
                    .as_ref()
                    .is_some_and(|b| !super::super::ServerOwner::backend_verified(b))
            {
                col()
                    .full_width()
                    .child(rune_theme_codenomad::feedback::retry_row(
                        t("rune.connect_error"),
                        layout::button(
                            t("sessionList.loadError.retry"),
                            !prefs.can_retry(),
                            |s: &mut Window| {
                                s.shared.borrow_mut().retry_general();
                                s.host_support.retry();
                            },
                        ),
                    ))
                    .children(s.config_files.has_editor().then(|| {
                        s.config_files
                            .view(layers, &s.shared, |s: &mut Window| &mut *s.config_files)
                    }))
            } else if s.host_support.config_files_failed(prefs) {
                rune_theme_codenomad::feedback::retry_row(
                    t("rune.connect_error"),
                    layout::button(t("sessionList.loadError.retry"), false, |s: &mut Window| {
                        s.host_support.retry()
                    }),
                )
            } else if s.host_support.config_files_unsupported(prefs) {
                rune_theme_codenomad::feedback::inline_error(t(
                    "settings.configFiles.errors.loadList",
                ))
            } else {
                rune_theme_codenomad::loading::status(t("rune.loading"))
            },
        ),
        Section::Advanced => {
            let server = server_slot(s, prefs, layers);
            (
                "advanced",
                col().full_width().children(super::super::advanced::page(
                    &s.shared,
                    server,
                    true,
                    s.advanced_help,
                    |s: &mut Window, choice| {
                        s.advanced_help = (s.advanced_help != Some(choice)).then_some(choice);
                    },
                    |owner| {
                        s.environment
                            .view(&owner.borrow(), owner, |s: &mut Window| &mut *s.environment)
                    },
                )),
            )
        }
        Section::Info => (
            "info",
            s.info.view_with_servers(
                &s.shared,
                s.servers_support(prefs),
                layers,
                |s: &mut Window| {
                    (s.section == Section::Info && s.confirm_close.is_none() && !s.closing)
                        .then_some(&mut *s.info)
                },
                |s: &mut Window| &mut *s.info,
                Some(|s: &mut Window| {
                    if s.section == Section::Info && s.confirm_close.is_none() && !s.closing {
                        s.deferred_open = None;
                        s.info.close();
                        s.section = Section::Remote;
                    }
                }),
            ),
        ),
    }
}
