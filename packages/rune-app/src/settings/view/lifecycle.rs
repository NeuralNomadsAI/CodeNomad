use super::{Section, ServerPicker, Window, chrome, layout, t, view};
use rune::{AppSpec, Cx, El, col};
use rune_theme_codenomad::layout::Layout;

#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub(in crate::settings) fn gallery_spec() -> AppSpec<Window> {
    let base = spec();
    AppSpec {
        init: Window::gallery_init,
        ..base
    }
}

pub(in crate::settings) fn spec() -> AppSpec<Window> {
    AppSpec {
        setup: Some(|s, wake| {
            let requested = {
                let mut prefs = s.shared.borrow_mut();
                prefs.window_wake = Some(wake.clone());
                std::mem::take(&mut prefs.open_section)
            };
            if let Some(requested) = requested {
                s.apply_requested_section(requested);
            }
            #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
            s.start_gallery_backend(&wake);
            let mut prefs = s.shared.borrow_mut();
            let show_memory = s.should_show_general_memory();
            s.memory_deferred = s.section == Section::General && !show_memory;
            prefs.show_memory(show_memory);
            if prefs.backend.is_some() {
                prefs.refresh();
            }
        }),
        poll: Some(|s, now, tx| {
            #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
            let gallery_connected = s.poll_gallery_backend();
            #[cfg(not(all(feature = "test-support", not(target_arch = "wasm32"))))]
            let gallery_connected = false;
            let locale = s
                .shared
                .borrow()
                .locale()
                .unwrap_or_else(crate::strings::locale);
            crate::strings::with_locale(locale, || {
                let close_requested = !s.config_files.busy()
                    && s.close_request
                        .as_ref()
                        .is_some_and(|request| request.requested.replace(false));
                if close_requested {
                    s.request_close(tx);
                    return true;
                }
                let requested = std::mem::take(&mut s.shared.borrow_mut().open_section);
                let jump = requested.is_some_and(|requested| s.apply_requested_section(requested));
                let mut prefs = s.shared.borrow_mut();
                let notification_permission_changed = s.notification_permission.poll(
                    s.section == Section::Notifications && !s.closing,
                    prefs.window_wake.as_ref(),
                );
                let changed = prefs.poll();
                let fonts = prefs.resolved_font_families();
                let fonts_changed = s.seen_fonts.as_ref() != Some(&fonts);
                if fonts_changed {
                    tx.set_font_families(fonts.0.clone(), fonts.1.clone());
                    s.seen_fonts = Some(fonts);
                }
                let palette_settled = s.general.settle_save(&mut prefs)
                    | s.general.sync_fonts(&prefs)
                    | fonts_changed;
                s.sync_close_guard(&prefs);
                let recording_ended = s.section == Section::Shortcuts
                    && s.shortcut_capture
                        .poll(&mut s.recording_shortcut, &prefs, tx);
                if changed && let Some(wake) = &prefs.main_wake {
                    wake();
                }
                let updated =
                    prefs.revision != std::mem::replace(&mut s.seen_revision, prefs.revision);
                let zoom = prefs.ui_zoom();
                let zoom_changed = s
                    .seen_ui_zoom
                    .replace(zoom)
                    .is_none_or(|prev| (prev - zoom).abs() >= 1e-4);
                if !s.general.dirty()
                    || s.pending_section
                        .is_some_and(|next| !s.can_open_section(&prefs, next))
                {
                    s.pending_section = None;
                }
                if let Some((epoch, _)) = s.after_palette_save
                    && epoch != prefs.binding_epoch()
                {
                    s.after_palette_save = None;
                }
                if !s.general.busy(&prefs)
                    && let Some((epoch, after)) = s.after_palette_save.take()
                    && epoch == prefs.binding_epoch()
                    && !s.general.dirty()
                    && !prefs.palette_save_failed()
                {
                    match after {
                        super::AfterPaletteSave::Close => {
                            drop(prefs);
                            s.request_close(tx);
                            return true;
                        }
                        super::AfterPaletteSave::Section(next) => {
                            let allowed = s.can_open_section(&prefs, next);
                            drop(prefs);
                            if allowed {
                                s.switch_section(next);
                                return true;
                            }
                            prefs = s.shared.borrow_mut();
                        }
                    }
                }
                if matches!(
                    s.confirm_close,
                    Some(super::CloseConfirm::Palette) if !s.general.dirty()
                ) || matches!(
                    s.confirm_close,
                    Some(super::CloseConfirm::ConfigFiles) if !s.config_files.dirty()
                ) || matches!(
                    s.confirm_close,
                    Some(super::CloseConfirm::Memory)
                        if !s.memory_editor.has_unsaved() || s.memory_editor.busy()
                ) {
                    s.confirm_close = None;
                }
                let editor_changed = prefs.poll_memory_editor(&mut s.memory_editor);
                let mut config_changed = false;
                if let Some(wake) = prefs.window_wake.clone() {
                    config_changed = s.host_support.poll(&prefs, &wake, !s.closing);
                }
                let deferred_changed = if s.deferred_open.is_some() {
                    drop(prefs);
                    let settled = s.settle_deferred_open();
                    prefs = s.shared.borrow_mut();
                    settled
                } else {
                    false
                };
                let memory_restored = if s.memory_deferred && s.should_show_general_memory() {
                    s.memory_deferred = false;
                    let restored = prefs.restore_general_memory();
                    if restored && let Some(wake) = &prefs.window_wake {
                        wake();
                    }
                    restored
                } else {
                    false
                };
                let servers_support = s.servers_support(&prefs);
                let shown = s.confirm_close.is_none() && !s.closing;
                let server_changed = prefs.window_wake.clone().is_some_and(|wake| {
                    let page = matches!(
                        s.section,
                        Section::General
                            | Section::Advanced
                            | Section::Voice
                            | Section::Providers
                            | Section::Missions
                    );
                    let before = s.server_settings.destination().map(std::rc::Rc::as_ptr);
                    let changed = s.server_settings.poll(
                        &mut prefs,
                        servers_support,
                        page && !s.closing,
                        &wake,
                    );
                    // A list or a confirmation opened for one server does not carry to another.
                    if s.server_settings.destination().map(std::rc::Rc::as_ptr) != before {
                        s.missions.close();
                    }
                    changed
                });
                s.server_settings
                    .sync_memory(&mut prefs, &mut s.memory_editor);
                let environment = s
                    .server_settings
                    .with_prefs(&mut prefs, |prefs| {
                        s.environment
                            .poll(prefs, s.section == Section::Advanced && !s.closing)
                    })
                    .unwrap_or(false);
                let opencode_destination = s.opencode.destination();
                if shown {
                    match s.section {
                        Section::OpenCode => s.opencode.follow(&mut prefs, servers_support),
                        Section::Remote | Section::Conversation => {
                            s.remote.follow(&mut prefs, servers_support)
                        }
                        Section::Info => s.info.follow(&mut prefs, servers_support),
                        Section::ConfigFiles => s.config_files.follow(&mut prefs, servers_support),
                        _ => false,
                    };
                }
                if let Some(wake) = prefs.window_wake.clone() {
                    let capable = s.host_support.config_files(&prefs);
                    config_changed |= s.config_files.poll_with_servers(
                        &prefs,
                        servers_support,
                        &wake,
                        capable
                            && s.section == Section::ConfigFiles
                            && s.confirm_close.is_none()
                            && !s.closing,
                    );
                    if s.section == Section::ConfigFiles
                        && (s.host_support.config_files_unsupported(&prefs)
                            || prefs.backend.is_none())
                        && !s.config_files.dirty()
                    {
                        s.section = Section::General;
                        prefs.show_memory(true);
                        config_changed = true;
                    }
                }
                if updated {
                    tx.set_title(crate::strings::with_locale(
                        prefs.locale().unwrap_or_else(crate::strings::locale),
                        || t("settings.title"),
                    ));
                }
                let status_changed = s.section == Section::OpenCode
                    && s.confirm_close.is_none()
                    && !s.closing
                    && prefs.window_wake.clone().is_some_and(|wake| {
                        prefs.show_opencode()
                            | s.opencode
                                .step_with_servers(&mut prefs, servers_support, &wake)
                    });
                // An open log level list never carries to another server.
                if s.opencode.destination() != opencode_destination {
                    s.logging.close();
                }
                let remote_changed = s.confirm_close.is_none()
                    && !s.closing
                    && prefs
                        .window_wake
                        .as_ref()
                        .is_some_and(|wake| match s.section {
                            Section::Remote => {
                                s.remote.poll_with_servers(&prefs, servers_support, wake)
                            }
                            Section::Conversation => {
                                s.remote.poll_bridges(&prefs, servers_support, wake)
                            }
                            _ => false,
                        });
                let info_changed = s.section == Section::Info
                    && s.confirm_close.is_none()
                    && !s.closing
                    && prefs.window_wake.as_ref().is_some_and(|wake| {
                        let changed = s.info.poll_with_servers(&prefs, servers_support, wake);
                        #[cfg(mobile)]
                        let changed = changed
                            | s.info
                                .poll_apk_open(&prefs, tx, |s: &mut Window| Some(&mut *s.info));
                        changed
                    });
                let stats_changed = prefs.window_wake.clone().is_some_and(|wake| {
                    let leave =
                        s.section == Section::Stats && !super::super::stats::supported(&prefs);
                    if leave {
                        s.section = Section::General;
                        prefs.show_memory(true);
                    }
                    s.stats.poll(
                        prefs.provider_target.as_ref().filter(|_| prefs.can_retry()),
                        s.section == Section::Stats && s.confirm_close.is_none() && !s.closing,
                        &wake,
                        now,
                        tx,
                    ) | leave
                });
                let missions_changed = prefs.window_wake.clone().is_some_and(|wake| {
                    let visible =
                        s.section == Section::Missions && s.confirm_close.is_none() && !s.closing;
                    s.server_settings
                        .with_prefs(&mut prefs, |prefs| s.missions.poll(prefs, &wake, visible))
                        .unwrap_or(false)
                });
                let speech_changed = prefs.window_wake.clone().is_some_and(|wake| {
                    s.speech.sound.shown =
                        s.section == Section::Providers && s.confirm_close.is_none() && !s.closing;
                    let visible =
                        s.section == Section::Voice && s.confirm_close.is_none() && !s.closing;
                    // Playback mode and format stay this device's, also under another server.
                    if visible && s.server_settings.destination().is_some() {
                        prefs.show_speech(true);
                    }
                    s.server_settings
                        .with_prefs(&mut prefs, |prefs| s.speech.poll(prefs, &wake, visible))
                        .unwrap_or_else(|| {
                            s.speech.close();
                            false
                        })
                });
                let leave_servers = s.section == Section::Servers
                    && (!prefs.multi_backend() || s.host_support.servers_unsupported(&prefs));
                if leave_servers {
                    s.servers.close();
                    s.section = Section::General;
                    prefs.show_memory(true);
                }
                let show_data_profiles = s.should_show_general_memory();
                let data_profiles_changed = prefs
                    .window_wake
                    .clone()
                    .is_some_and(|wake| s.data_profiles.poll(show_data_profiles, &wake));
                let servers_changed = s.servers.poll(
                    &mut prefs,
                    s.section == Section::Servers && s.confirm_close.is_none() && !s.closing,
                ) | leave_servers;
                let sidecars_changed = s.sidecars.poll_target(
                    &mut prefs,
                    servers_support,
                    s.section == Section::SideCars && s.confirm_close.is_none() && !s.closing,
                );
                s.providers.observe_visibility(&mut prefs);
                drop(prefs);
                if s.servers.take_opened() {
                    s.request_close(tx);
                }
                let prefs = s.shared.borrow();
                let target = prefs.provider_target.as_ref().filter(|_| prefs.can_retry());
                let providers_changed =
                    if s.section == Section::Providers && s.confirm_close.is_none() && !s.closing {
                        s.providers.poll(
                            target,
                            now,
                            prefs.window_wake.as_ref(),
                            tx,
                            true,
                            |s: &mut Window| &mut *s.providers,
                        )
                    } else {
                        s.providers.poll_hidden(target, prefs.window_wake.as_ref())
                    };
                gallery_connected
                    | (s.section == Section::Shortcuts && crate::platform::keyboard::poll(true, tx))
                    | jump
                    | updated
                    | zoom_changed
                    | palette_settled
                    | status_changed
                    | remote_changed
                    | info_changed
                    | stats_changed
                    | missions_changed
                    | speech_changed
                    | data_profiles_changed
                    | servers_changed
                    | sidecars_changed
                    | notification_permission_changed
                    | providers_changed
                    | editor_changed
                    | environment
                    | config_changed
                    | server_changed
                    | deferred_changed
                    | memory_restored
                    | recording_ended
            })
        }),
        on_key: Some(|s, event, tx| {
            if event.key != rune::Key::Escape {
                return false;
            }
            if tx.key_repeat() {
                return true;
            }
            if s.confirm_close.take().is_some() {
                s.cancel_close_main();
                s.sync_general_memory();
            } else if s.narrow.close_picker_focus(tx) {
            } else if s.pending_section.take().is_some() {
                s.sync_general_memory();
            } else if s.general.dismiss_overlay() {
            } else if matches!(
                s.section,
                Section::General
                    | Section::Advanced
                    | Section::Voice
                    | Section::Providers
                    | Section::Missions
            ) && s.server_settings.dismiss_picker()
            {
            } else if event.mods == rune::Mods::default()
                && s.section == Section::OpenCode
                && s.opencode.dismiss_overlays()
            {
            } else if s.section == Section::Providers
                && (s.providers.dismiss_modal(tx) || s.speech.sound.dismiss_modal())
            {
            } else if s.memory_editor.shown() {
                s.memory_editor.dismiss();
            } else if s.section == Section::General
                && (s.shared.borrow_mut().dismiss_memory_overlay()
                    || s.data_profiles.dismiss_overlay())
            {
            } else if s.section == Section::Missions && s.missions.cancel_confirm() {
            } else if s.section == Section::Voice && s.speech.cancel_overlays() {
            } else if s.section == Section::Servers && s.servers.dismiss_overlay() {
            } else if s.section == Section::SideCars && s.sidecars.dismiss_picker() {
            } else if matches!(s.section, Section::Remote | Section::Conversation)
                && s.remote.dismiss_picker()
            {
            } else if s.section == Section::ConfigFiles && s.config_files.dismiss_picker() {
            } else if s.section == Section::Info && s.info.dismiss_picker() {
            } else {
                let cancelled = s.shared.borrow_mut().cancel_memory_cleanup_confirmation();
                if !cancelled {
                    s.request_close(tx);
                }
            }
            true
        }),
        #[cfg(any(test, feature = "test-support"))]
        scenes: &[
            ("settings", |s| s.shared.borrow_mut().fixture()),
            ("general", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::General;
            }),
            ("picker-open", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::General;
                s.narrow.open_picker_for_gallery();
            }),
            ("conversation", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::Conversation;
            }),
            ("hotkeys", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::Shortcuts;
            }),
            ("notifications", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::Notifications;
            }),
            ("voice", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::Voice;
            }),
            ("remote", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::Remote;
            }),
            ("servers", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_servers(crate::strings::locale());
                s.servers.fixture();
                s.section = Section::Servers;
            }),
            ("general-bench", |s| {
                let mut prefs = s.shared.borrow_mut();
                prefs.fixture_servers(crate::strings::locale());
                prefs.provider_target = Some(super::providers::Target::fixture_online());
                prefs.memory.fixture_project_badges();
                drop(prefs);
                s.servers.fixture();
                s.data_profiles.fixture_dev(false);
                s.section = Section::General;
            }),
            ("general-profiles-open", |s| {
                let mut prefs = s.shared.borrow_mut();
                prefs.fixture_servers(crate::strings::locale());
                prefs.provider_target = Some(super::providers::Target::fixture_online());
                prefs.memory.fixture_project_badges();
                drop(prefs);
                s.servers.fixture();
                s.data_profiles.fixture_dev(true);
                s.section = Section::General;
            }),
            ("opencode", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_opencode(crate::strings::locale());
                s.section = Section::OpenCode;
                s.opencode.fixture();
            }),
            ("providers", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::Providers;
            }),
            ("missions", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::Missions;
            }),
            ("stats", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::Stats;
            }),
            ("advanced", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::Advanced;
            }),
            ("info", |s| {
                s.shared
                    .borrow_mut()
                    .fixture_locale(crate::strings::locale());
                s.section = Section::Info;
            }),
        ],
        ..chrome::spec(t("settings.title"), Window::default, view)
    }
}

pub(in crate::settings) fn focus(s: &mut Window, focused: bool, _: &mut rune::Tx) {
    s.focused.set(focused);
    if focused {
        s.notification_permission.invalidate();
        if let Some(wake) = &s.shared.borrow().window_wake {
            wake();
        }
    }
}

pub(in crate::settings) fn closed(s: &mut Window, _: &mut rune::Tx) {
    use crate::platform::automation::{SETTINGS_WINDOW_ID, close_secondary};
    close_secondary(SETTINGS_WINDOW_ID);
    s.focused.set(false);
    crate::platform::preferences_placement::closed();
    {
        let mut prefs = s.shared.borrow_mut();
        prefs.hide_opencode();
        prefs.show_speech(false);
    }
    s.speech.close();
    if !s.retain_editor_on_native_close() {
        s.close(crate::settings::warn_save_failed);
        if let Some(request) = &s.close_request {
            #[cfg(any(windows, target_os = "linux"))]
            request.preferences_guard.borrow_mut().take();
            if let Some(exit) = request.close_main_after.take() {
                request.close_main_now.set(Some(exit));
            }
        }
        if let Some(wake) = &s.shared.borrow().main_wake {
            wake();
        }
    }
}

pub(in crate::settings) fn save_warning(locale: &&'static str, cx: &mut Cx<&'static str>) -> El {
    settings_warning(locale, cx, "settings.preferenceSaveFailed")
}

#[cfg(any(windows, target_os = "linux"))]
pub(in crate::settings) fn quit_blocked(locale: &&'static str, cx: &mut Cx<&'static str>) -> El {
    settings_warning(locale, cx, "rune.quitBlocked")
}

fn settings_warning(locale: &&'static str, cx: &mut Cx<&'static str>, key: &str) -> El {
    use rune_theme_codenomad::Space;
    const OK: &str = "settings-save-warning-ok";
    crate::strings::with_locale(locale, || {
        layout::render(cx, |_| {
            col()
                .full_width()
                .full_height()
                .reading_surface()
                .pad(Space::Lg)
                .separate(Space::Md)
                .on_key(|_: &mut &str, event, tx| {
                    if event.mods == rune::Mods::default()
                        && matches!(event.key, rune::Key::Escape | rune::Key::Enter)
                    {
                        if !tx.key_repeat() {
                            tx.close_window();
                        }
                        true
                    } else {
                        false
                    }
                })
                .child(rune_theme_codenomad::feedback::inline_alert(t(key)))
                .child(rune_theme_codenomad::button::modal_footer([
                    layout::primary_button_tx(
                        t("alertDialog.actions.ok"),
                        false,
                        |_: &mut &str, tx| {
                            tx.close_window();
                        },
                    )
                    .key(OK)
                    .autofocus()
                    .on_mount(|_: &mut &str, tx| tx.focus(OK, true)),
                ]))
        })
        .locale_direction(locale)
    })
}
