use crate::{
    State,
    components::button_tx,
    launcher::{self, recent},
    screen, settings,
    shell::{self, tab_rename, temporary},
    strings::{locale, t},
    workspace,
};
use rune::{Cx, El, Tx, col, text};
use rune_theme_codenomad::{
    Space,
    action_menu::{self, MenuTrigger},
    field_kit, launcher as theme,
    layout::{self, Layout, literal_field},
    search_field::SearchField,
    shell::icons,
};
use std::rc::Rc;

#[cfg(test)]
mod tests;

const GITHUB_URL: &str = "https://github.com/NeuralNomadsAI/CodeNomad";
const DISCORD_URL: &str =
    "https://discord.com/channels/1391832426048651334/1458412028325793887/1464701235683917945";

fn build_recent_menu(s: &State, entry: &recent::RecentEntry, disabled: bool) -> (El, Option<El>) {
    let Some(l) = s.screen.launcher() else {
        return (rune::el(), None);
    };
    let disabled = disabled || launcher::saved_server::saving_recents(l);
    let scope = s.input_scope.clone();
    let key = recent::path_menu_key(&entry.path);
    let label = format!(
        "{} · {}",
        t("folderSelection.recent.actions"),
        entry.display_name
    );
    let trigger_key = format!("{key}:trigger");

    let rename_path = entry.path.clone();
    let rename_tab_key = entry.open_tab_key.clone();
    let rename_seed = entry.display_name.clone();
    let rename_return = trigger_key.clone();
    let mut rename_item = action_menu::Item::new(
        "rename",
        t("folderSelection.recent.rename"),
        screen::action_tx(&scope, move |s: &mut State, tx: &mut Tx| {
            if let Some(tab_key) = rename_tab_key.as_deref()
                && workspace::tab_rename_seed(s, tab_key).is_some()
            {
                tab_rename::open_for_tab_with_return_focus(
                    s,
                    tab_key,
                    Some(rename_return.clone()),
                    tx,
                );
            } else {
                tab_rename::open_for_folder(
                    s,
                    &rename_path,
                    &rename_seed,
                    Some(rename_return.clone()),
                    tx,
                );
            }
        }),
    );
    rename_item.icon = Some(Rc::new(|| action_menu::item_icon(&icons::PENCIL)));
    rename_item.disabled = disabled;

    let remove_path = entry.path.clone();
    let mut remove_item = action_menu::Item::new(
        "remove",
        t("folderSelection.recent.remove"),
        screen::action_tx(&scope, move |s: &mut State, tx: &mut Tx| {
            launcher::remove_recent(s, &remove_path, tx);
        }),
    );
    remove_item.icon = Some(Rc::new(|| action_menu::item_icon(&theme::TRASH)));
    remove_item.disabled = disabled;

    let mut menu = action_menu::Menu::new(
        &key,
        &label,
        vec![Rc::new(rename_item), Rc::new(remove_item)],
    );
    menu.min_width = Some(action_menu::WIDE_MIN_WIDTH);
    menu.single_line_labels = true;
    let open_key = key.clone();
    let open_scope = scope;
    menu.on_open_change = Some(Rc::new(move |s: &mut State, open, _| {
        if s.current_scope(&open_scope)
            && let Some(l) = s.screen.launcher_mut()
        {
            if open {
                l.open_recent_menu = Some(open_key.clone());
            } else if l.open_recent_menu.as_deref() == Some(open_key.as_str()) {
                l.open_recent_menu = None;
            }
        }
    }));
    action_menu::view(
        &l.recent_menu,
        launcher::recent_menu_state,
        Rc::new(menu),
        MenuTrigger::compact(&label),
        theme::menu_viewport_width(s.shell.width()),
    )
}

fn connect_form(s: &State, l: &launcher::Launcher, busy: bool) -> El {
    let scope = s.input_scope.clone();
    if let Some(selected) = &l.saved_server {
        let mut content = col()
            .full_width()
            .separate(Space::Sm)
            .child(text(&selected.profile.base_url).literal_direction());
        if launcher::saved_server::secrets(l) {
            content = content
                .child(text(t("authRecovery.username")))
                .child(
                    literal_field(&selected.username)
                        .label(t("authRecovery.username"))
                        .disabled(busy)
                        .on_edit(screen::edit(&scope, screen::Editor::ServerUsername))
                        .build(&field_kit(layout::dark()))
                        .key("saved-server-username"),
                )
                .child(text(t("authRecovery.password")))
                .child(
                    literal_field(&l.password)
                        .label(t("authRecovery.password"))
                        .secure()
                        .disabled(busy)
                        .on_edit(screen::edit(&scope, screen::Editor::Password))
                        .on_submit(screen::action_tx(&scope, launcher::connect))
                        .build(&field_kit(layout::dark()))
                        .key("server-password"),
                );
            if selected.profile.base_url.starts_with("https://") {
                content = content.child(text(t("remoteBrowse.pairingLink"))).child(
                    literal_field(&selected.pairing)
                        .label(t("remoteBrowse.pairingLink"))
                        .secure()
                        .disabled(busy)
                        .on_edit(screen::edit(&scope, screen::Editor::ServerPairing))
                        .on_submit(screen::action_tx(&scope, launcher::connect))
                        .build(&field_kit(layout::dark()))
                        .key("saved-server-pairing"),
                );
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            content =
                content.children(l.access_request.waiting_view(screen::action(&scope, |s| {
                    if let Some(l) = s.screen.launcher_mut() {
                        l.access_request.toggle_info();
                    }
                })));
            if !l.access_request.active() && launcher::saved_server::can_request_access(l) {
                content = content.child(button_tx(
                    "saved-server-request-device-access",
                    t("remoteControl.approval.request"),
                    busy,
                    screen::action_tx(&scope, launcher::saved_server::request_access),
                ));
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        let (approval_active, approval_cancellable) =
            (l.access_request.active(), l.access_request.cancellable());
        #[cfg(target_arch = "wasm32")]
        let (approval_active, approval_cancellable) = (false, false);
        return theme::section_padding(
            content.child(
                layout::action_row()
                    .children(launcher::saved_server::can_forget(l).then(|| {
                        button_tx(
                            "saved-server-forget-connection",
                            t("rune.servers.forgetConnection"),
                            busy,
                            screen::action_tx(&scope, launcher::saved_server::forget),
                        )
                    }))
                    .child(button_tx(
                        "saved-server-back",
                        t(if approval_cancellable {
                            "alertDialog.actions.cancel"
                        } else {
                            "remoteBrowse.back"
                        }),
                        busy && (!l.saved_server_connecting
                            || (approval_active && !approval_cancellable)),
                        screen::action_tx(&scope, launcher::saved_server::back),
                    ))
                    .child(button_tx(
                        "connect",
                        t("folderSelection.servers.dialog.connect"),
                        busy,
                        screen::action_tx(&scope, launcher::connect),
                    )),
            ),
        );
    }
    #[cfg(target_arch = "wasm32")]
    let password = !crate::platform::pairing::available();
    #[cfg(not(target_arch = "wasm32"))]
    let password = launcher::show_password_field(
        &l.address.text,
        &l.password.text,
        l.authentication_required,
        l.password_required,
        l.is_paired_session(),
        cfg!(mobile),
    );
    let address_disabled = l.authentication_required && !l.is_paired_session();
    #[cfg(not(target_arch = "wasm32"))]
    let address_disabled = address_disabled || l.access_request.active();
    let address_label = t("folderSelection.browseMenu.addField");
    let action_busy = busy || l.is_qr_scan_pending();

    let address_input = literal_field(&l.address)
        .disabled(address_disabled)
        .label(address_label)
        .input_mode(rune::InputMode::Url)
        .on_edit(screen::edit(&scope, screen::Editor::Address))
        .on_submit(screen::action_tx(&scope, launcher::connect))
        .build(&field_kit(layout::dark()))
        .key("server-address");
    #[cfg(not(target_arch = "wasm32"))]
    let address_control = theme::connect_address_row(
        address_input,
        launcher::qr_scan_available(address_disabled, l.qr_scan_platform_enabled()).then(|| {
            theme::ConnectAddressAction {
                key: "scan-qr-code",
                glyph: &theme::SCAN_QR_CODE,
                label: t("remoteControl.pairing.qrAlt"),
                disabled: action_busy,
                on_press: Box::new(screen::action_tx(&scope, launcher::start_qr_scan)),
            }
        }),
    );
    #[cfg(target_arch = "wasm32")]
    let address_control = address_input;

    let mut form = col()
        .full_width()
        .separate(Space::Sm)
        .child(text(address_label))
        .child(address_control);
    if password {
        form = form.child(text(t("authRecovery.password"))).child(
            literal_field(&l.password)
                .label(t("authRecovery.password"))
                .secure()
                .autofill(rune::Autofill::CurrentPassword)
                .on_edit(screen::edit(&scope, screen::Editor::Password))
                .on_submit(screen::action_tx(&scope, launcher::connect))
                .build(&field_kit(layout::dark()))
                .key("server-password"),
        );
    }
    let actions = layout::action_row().separate(Space::Sm).child(button_tx(
        "connect",
        t("folderSelection.servers.dialog.connect"),
        action_busy,
        screen::action_tx(&scope, launcher::connect),
    ));
    form = form.child(actions);
    #[cfg(not(target_arch = "wasm32"))]
    {
        form = form.children(launcher::access_request::view(s, l, action_busy));
    }
    theme::section_padding(form)
}

fn hero_section(s: &State) -> El {
    let scope = s.input_scope.clone();
    let loc = locale();
    let stars_count = s.screen.launcher().and_then(|l| l.github_stars.count());
    let stars_label = t("folderSelection.links.githubStars");
    let stars_caption =
        stars_count.map(|count| launcher::github_stars::format_compact_count(loc, count));
    let stars_tooltip = launcher::github_stars::format_tooltip(loc, stars_label, stars_count);
    let links = vec![
        theme::link_button(
            "launcher-link-sponsor",
            theme::LinkGlyph::Icon(&theme::HEART),
            Some(t("newTab.sponsor")),
            t("newTab.sponsor"),
            t("newTab.sponsor"),
            screen::action_tx(&scope, shell::open_sponsor_page),
        ),
        theme::link_button(
            "launcher-link-github",
            theme::LinkGlyph::Icon(&theme::GITHUB),
            None,
            t("folderSelection.links.github"),
            t("folderSelection.links.github"),
            screen::action_tx(&scope, |_, tx| {
                let _ = tx.open_url_then(GITHUB_URL, |_: &mut State, _, _| {});
            }),
        ),
        theme::link_button(
            "launcher-link-stars",
            theme::LinkGlyph::Stars,
            stars_caption.as_deref(),
            stars_label,
            &stars_tooltip,
            screen::action_tx(&scope, |_, tx| {
                let _ = tx.open_url_then(GITHUB_URL, |_: &mut State, _, _| {});
            }),
        ),
        theme::link_button(
            "launcher-link-discord",
            theme::LinkGlyph::Icon(&theme::DISCORD),
            None,
            t("folderSelection.links.discord"),
            t("folderSelection.links.discord"),
            screen::action_tx(&scope, |_, tx| {
                let _ = tx.open_url_then(DISCORD_URL, |_: &mut State, _, _| {});
            }),
        ),
    ];
    theme::hero(t("folderSelection.logoAlt"), t("window.title.main"), links)
}

/// The computer whose folders this launcher lists, as an icon and a name: a saved server
/// profile, the computer a paired device remote-controls, a computer this client reaches
/// from elsewhere, or this one.
fn source_display(l: &launcher::Launcher) -> (&'static theme::SourceIcon, &str) {
    if let Some(selected) = l.saved_server.as_ref() {
        (&theme::GLOBE, &selected.profile.name)
    } else if l.is_paired_session() {
        (
            &theme::MONITOR_SMARTPHONE,
            t("folderSelection.browseMenu.pairedComputer"),
        )
    } else if launcher::remote_client(l) {
        (
            &theme::LAPTOP,
            t("folderSelection.browseMenu.remoteComputer"),
        )
    } else {
        (&theme::LAPTOP, t("folderSelection.browseMenu.thisComputer"))
    }
}

fn saved_servers_supported(s: &State, l: &launcher::Launcher) -> bool {
    l.saved_server.is_none()
        && !l.authentication_required
        && settings::multi_backend(s)
        && launcher::saved_server::has_restorable_home(l)
        && l.connection.as_ref().is_some_and(|backend| {
            settings::ServerOwner::backend_verified(backend)
                && (backend.client.server_identity().is_none()
                    || backend.client.supports("saved-profile-open"))
        })
        && l.version_meta
            .as_ref()
            .is_some_and(launcher::VersionMeta::allows_saved_profile_open)
}

fn server_add_supported(s: &State, l: &launcher::Launcher) -> bool {
    l.saved_server.is_none()
        && !l.authentication_required
        && settings::multi_backend(s)
        && l.connection
            .as_ref()
            .is_some_and(settings::ServerOwner::backend_verified)
        && l.version_meta
            .as_ref()
            .is_some_and(launcher::VersionMeta::allows_server_add)
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let Some(l) = s.screen.launcher() else {
        return rune::el();
    };
    #[cfg(target_arch = "wasm32")]
    if l.connection.is_none() && crate::platform::pairing::required(s) {
        return rune::el();
    }
    let scope = s.input_scope.clone();
    let waiting = !workspace::input_ready(s);
    let busy = l.pending || l.managed_renewal.is_some();
    let viewport_width = theme::viewport_width(cx, s.shell.width());
    let stacked = theme::is_stacked(viewport_width);
    let corner_actions = theme::uses_corner_actions(viewport_width);
    let hero = hero_section(s);

    let status = if busy || l.error.is_some() {
        let mut block = col().full_width().separate(Space::Xs);
        if busy {
            block = block.child(rune_theme_codenomad::loading::status(t("rune.loading")));
        }
        if let Some(error) = l.error {
            block = block.child(rune_theme_codenomad::feedback::inline_error(t(error)));
        }
        Some(block)
    } else {
        None
    };

    let version_footer = (|| {
        let label = l
            .version_meta
            .as_ref()
            .and_then(recent::format_version_pill);
        let release = crate::launcher::update_offer(s).map(|offer| {
            let url = offer.url.clone();
            let tooltip = rune_theme_codenomad::catalogue::format(
                locale(),
                "releases.devUpdateAvailable.message",
                &[("version", offer.version.as_str())],
            );
            #[cfg(not(target_arch = "wasm32"))]
            let action_label = if cfg!(target_os = "android") {
                t("settings.info.updates.downloadApk")
            } else if crate::platform::updater::in_place_ready()
                && s.desktop_updates
                    .installable_offer(&offer.version)
                    .is_some()
            {
                t("releases.desktop.install")
            } else {
                t("releases.devUpdateAvailable.action")
            };
            #[cfg(target_arch = "wasm32")]
            let action_label = t("releases.devUpdateAvailable.action");
            let on_open = screen::action_tx(&scope, move |s: &mut State, tx| {
                #[cfg(not(target_arch = "wasm32"))]
                if cfg!(target_os = "android") {
                    crate::launcher::desktop_updates::open_apk(s, &offer.version, tx);
                    return;
                }
                #[cfg(not(target_arch = "wasm32"))]
                if crate::launcher::start_desktop_update_install_for_version(s, &offer.version, tx)
                {
                    return;
                }
                let _ = s;
                let _ = tx.open_url_then(&url, |_: &mut State, _, _| {});
            });
            (action_label, tooltip, on_open)
        });
        if label.is_none() && release.is_none() {
            return None;
        }
        Some(match release {
            Some((action_label, tooltip, on_open)) => theme::version_pill(
                label.as_deref(),
                Some(theme::VersionReleaseLink {
                    label: action_label,
                    tooltip: &tooltip,
                    on_open: Box::new(on_open),
                }),
            ),
            None => theme::version_pill::<State>(label.as_deref(), None),
        })
    })();

    if l.connection.is_none() || l.authentication_required || launcher::saved_server::can_forget(l)
    {
        let card = theme::card(
            "launcher-connect-card",
            l.saved_server.as_ref().map_or_else(
                || t("folderSelection.servers.dialog.title"),
                |selected| &selected.profile.name,
            ),
            t("folderSelection.servers.dialog.title"),
            None,
            None,
            connect_form(s, l, busy),
            None,
            false,
        );
        return theme::shell(
            stacked,
            false,
            None,
            hero,
            theme::single_column(card),
            status,
            version_footer,
        )
        .on_key(launcher::saved_server::escape);
    }

    let temp_action = temporary::host_supports_temporary(s).then(|| {
        theme::top_action_button(
            "new-temporary-tab",
            &icons::HOURGLASS,
            t("newTab.temporary"),
            settings::with_shortcut_label(
                s,
                t("folderSelection.temporary.description"),
                "new-temporary-instance",
            ),
            !temporary::can_create(s),
            screen::action_tx(&scope, |s, tx| {
                temporary::create(s, tx);
            }),
        )
    });
    let clone_action = launcher::clone::host_supports_clone(s).then(|| {
        theme::top_action_button(
            launcher::clone::CLONE_BUTTON_KEY,
            &theme::GIT_BRANCH,
            t("folderSelection.clone.button"),
            t("folderSelection.clone.button").to_owned(),
            l.pending || waiting,
            screen::action_tx(&scope, |s, tx| {
                let _ = launcher::clone::open(s, tx);
            }),
        )
    });
    let top_actions = (temp_action.is_some() || clone_action.is_some())
        .then(|| theme::top_actions(temp_action, clone_action));

    // Left card: Browse (This computer + saved servers + SideCars + + New SideCar + bottom
    // server-add field matching Solid BrowseMenu).
    let saved_servers = if saved_servers_supported(s, l) {
        settings::remote_servers_snapshot(s)
    } else {
        Vec::new()
    };
    let sidecars_supported = l.saved_server.is_none()
        && !l.authentication_required
        && l.connection
            .as_ref()
            .is_some_and(|backend| backend.client.supports("sidecars"));
    let sidecars = if sidecars_supported {
        settings::sidecars_snapshot(s)
    } else {
        Vec::new()
    };
    let remote = l.saved_server.as_ref();
    // A browsed saved server's SideCars, shown as that server's preview content.
    let remote_sidecars: Vec<_> = launcher::remote_sidecars::browsed_server(l)
        .map(|server| {
            launcher::remote_sidecars::items(l)
                .iter()
                .map(|sidecar| (sidecar.clone(), server.clone()))
                .collect()
        })
        .unwrap_or_default();
    let (source_icon, source_label) = source_display(l);
    let browse_count =
        recent::format_item_count(1 + saved_servers.len() + sidecars.len() + remote_sidecars.len());
    let browse_help = (crate::platform::folder_picker_available() || launcher::remote_host(l))
        .then(|| settings::with_shortcut_label(s, source_label, "browse-folder"));
    let folder_rows = launcher::folders::rows(l, &scope, l.pending || waiting);
    let mut browse_body = col().full_width().child(theme::browse_row(
        "browse",
        source_icon,
        source_label,
        None,
        browse_help,
        l.pending || waiting,
        screen::action_tx(&scope, launcher::browse),
    ));
    if remote.is_some() {
        let label = t("directoryBrowser.currentFolder.inputAriaLabel");
        let field = literal_field(&l.folder)
            .label(label)
            .disabled(busy || waiting)
            .on_edit(screen::edit(&scope, screen::Editor::Folder))
            .on_submit(screen::action_tx(&scope, launcher::open))
            .build(&field_kit(layout::dark()))
            .key("saved-server-folder");
        browse_body = browse_body.child(theme::section_padding(
            col()
                .full_width()
                .separate(Space::Xs)
                .child(field)
                .child(button_tx(
                    "saved-server-open-folder",
                    t("directoryBrowser.openCurrent"),
                    busy || waiting || l.folder.text.trim().is_empty(),
                    screen::action_tx(&scope, launcher::open),
                )),
        ));
        browse_body = browse_body.child(button_tx(
            "saved-server-back",
            t("remoteBrowse.back"),
            busy && !l.saved_server_connecting,
            screen::action_tx(&scope, launcher::saved_server::back),
        ));
    }
    if !folder_rows.is_empty() {
        browse_body = browse_body.child(theme::section_padding(
            col().full_width().separate(Space::Sm).children(folder_rows),
        ));
    }
    for profile in &saved_servers {
        let name = codenomad_client::settings::servers::display_name(profile, &saved_servers);
        let a11y_label = rune_theme_codenomad::catalogue::format(
            locale(),
            "folderSelection.remoteProject.openProject",
            &[("name", name.as_str())],
        );
        let row_key = format!("launcher-saved-server-{}", profile.id);
        let target = profile.clone();
        browse_body = browse_body.child(
            theme::browse_row(
                &row_key,
                &theme::SERVER,
                &name,
                None,
                Some(profile.base_url.clone()),
                l.pending || waiting,
                screen::action_tx(&scope, move |s, tx| {
                    let Some((allow_secrets, allowed)) = s.screen.launcher().map(|l| {
                        (
                            launcher::server_add::secret_entry_allowed(l),
                            saved_servers_supported(s, l),
                        )
                    }) else {
                        return;
                    };
                    if allowed {
                        launcher::saved_server::select(s, target.clone(), allow_secrets, tx);
                    }
                }),
            )
            .label(a11y_label),
        );
    }
    let sidecar_rows = sidecars.into_iter().map(|sidecar| (sidecar, None)).chain(
        remote_sidecars
            .into_iter()
            .map(|(sidecar, server)| (sidecar, Some(server))),
    );
    for (sidecar, server) in sidecar_rows {
        let status_key = match sidecar.status {
            codenomad_client::sidecars::SideCarStatus::Running => "sidecars.status.running",
            codenomad_client::sidecars::SideCarStatus::Stopped => "sidecars.status.stopped",
        };
        let row_key = if server.is_some() {
            format!("launcher-remote-sidecar-{}", sidecar.id)
        } else {
            format!("launcher-sidecar-{}", sidecar.id)
        };
        let name = sidecar.name.clone();
        let row_disabled = l.pending || waiting || !sidecar.status.is_running();
        let open_target = sidecar.clone();
        browse_body = browse_body.child(theme::browse_row(
            &row_key,
            &theme::GLOBE,
            &name,
            Some(t(status_key)),
            None,
            row_disabled,
            screen::action_tx(&scope, move |s, tx| match &server {
                Some(server) => {
                    crate::workspace::open_remote_sidecar_in_tab(
                        s,
                        open_target.clone(),
                        server.clone(),
                        tx,
                    );
                }
                None => {
                    crate::workspace::open_sidecar_in_tab(s, open_target.clone(), None, tx);
                }
            }),
        ));
    }
    if sidecars_supported {
        browse_body = browse_body.child(theme::browse_row(
            "launcher-new-sidecar",
            &theme::PLUS,
            t("folderSelection.newSidecar"),
            None,
            None,
            l.pending || waiting,
            screen::action_tx(&scope, |s, _| {
                settings::open_sidecars(s);
            }),
        ));
    }
    let allows_server_add = server_add_supported(s, l);
    let stacked_metrics = theme::measure_stacked(
        cx,
        stacked,
        allows_server_add,
        l.server_add.browse_height_hold(),
    );
    let browse_footer = allows_server_add.then(|| {
        launcher::server_add::view(s, l.pending || waiting, stacked_metrics.browse_height)
    });

    let browse_card = theme::card(
        theme::BROWSE_CARD_KEY,
        t("folderSelection.browseMenu.title"),
        t("folderSelection.browseMenu.title"),
        Some(browse_count),
        None,
        browse_body,
        browse_footer,
        true,
    );

    // Right card: Recent tabs.
    let all_recents = recent::collect_recent_entries(s);
    let has_recents = !all_recents.is_empty();
    let recents: Vec<_> = all_recents
        .into_iter()
        .filter(|entry| {
            recent::matches_query(
                &l.recent_query.text,
                &[&entry.display_name, &entry.path, &entry.display_path],
            )
        })
        .collect();
    let recent_count = recent::format_item_count(recents.len());
    let now_ms = recent::now_epoch_ms();
    let source_prefix = format!("{source_label} ·");
    let retry = l.projects_stale.then(|| {
        theme::subtle_button(
            "refresh-projects",
            t("sessionList.loadError.retry"),
            l.pending || l.projects_refresh.is_some() || waiting,
            screen::action_tx(&scope, |s: &mut State, _| {
                launcher::refresh_projects(s);
            }),
        )
    });
    let recent_header_right = Some(theme::recent_header_right(retry, source_icon, source_label));

    let recent_filter = has_recents.then(|| {
        let field = SearchField::boxed(
            layout::hinted_field(&l.recent_query, t("newInstanceLauncher.searchPlaceholder"))
                .label(t("newInstanceLauncher.searchLabel"))
                .input_mode(rune::InputMode::Search)
                .autofill(rune::Autofill::Off)
                .on_edit({
                    let scope = scope.clone();
                    move |s: &mut State| {
                        if s.current_scope(&scope)
                            && let Some(l) = s.screen.launcher_mut()
                        {
                            &mut l.recent_query
                        } else {
                            &mut s.rejected_edit
                        }
                    }
                }),
            "recent-filter",
        )
        .clear_button(
            !l.recent_query.text.is_empty(),
            t("sessionList.status.clear"),
            screen::action_tx(&scope, |s, tx| {
                if let Some(l) = s.screen.launcher_mut() {
                    l.recent_query = rune::TextEdit::new("");
                }
                tx.focus("recent-filter", tx.focus_visible());
            }),
        )
        .build();
        theme::section_padding(field)
    });
    let recent_body = if !has_recents {
        rune_theme_codenomad::feedback::EmptyState::row(t("newInstanceLauncher.empty"))
            .pad(Space::Lg)
            .centered()
            .build()
    } else if recents.is_empty() {
        col().full_width().children(recent_filter).child(
            rune_theme_codenomad::feedback::EmptyState::row(t("newInstanceLauncher.noMatch"))
                .pad(Space::Lg)
                .centered()
                .build(),
        )
    } else {
        let mut list = col().full_width().role("list");
        for entry in &recents {
            let primary_key = match &entry.project_id {
                Some(id) => format!("project-{id}"),
                None => recent::recent_row_key(&entry.path),
            };
            let rel = entry
                .last_accessed
                .map(|ts| recent::format_relative_time(ts, now_ms));
            let a11y_label = format!("{} · {}", entry.display_name, entry.display_path);
            let open_badge = entry.open_tab_key.as_ref().map(|tab_key| {
                let target = tab_key.clone();
                let badge_a11y = format!(
                    "{} · {}",
                    t("folderSelection.recent.switchToOpenProject"),
                    entry.display_name
                );
                theme::open_badge_button(
                    &recent::open_badge_key(&entry.path),
                    t("folderSelection.recent.openBadge"),
                    &badge_a11y,
                    t("folderSelection.recent.switchToOpenProject"),
                    l.pending || waiting,
                    screen::action_tx(&scope, move |s: &mut State, tx: &mut Tx| {
                        workspace::select(s, &target, tx);
                    }),
                )
            });
            let open_elsewhere = entry
                .open_elsewhere
                .then(|| t("folderSelection.recent.openElsewhere"));
            let (trigger, _popover) = build_recent_menu(s, entry, l.pending || waiting);
            let open_path = entry.path.clone();
            list = list.child(theme::recent_row(
                &primary_key,
                &theme::FOLDER,
                &entry.display_name,
                Some(&source_prefix),
                &entry.display_path,
                rel.as_deref(),
                open_badge,
                open_elsewhere,
                trigger,
                &a11y_label,
                l.pending || waiting,
                screen::action_tx(&scope, move |s: &mut State, tx: &mut Tx| {
                    launcher::choose_project(s, &open_path, tx);
                }),
            ));
        }
        col().full_width().children(recent_filter).child(list)
    };

    let recent_card = theme::card(
        theme::RECENT_CARD_KEY,
        t("newInstanceLauncher.recentTitle"),
        t("newInstanceLauncher.recentTitle"),
        Some(recent_count),
        recent_header_right,
        recent_body,
        None,
        true,
    );

    theme::shell(
        stacked,
        corner_actions,
        top_actions,
        hero,
        theme::columns(stacked, stacked_metrics, browse_card, recent_card),
        status,
        version_footer,
    )
    .on_key(launcher::saved_server::escape)
}

pub fn overlays(s: &State, layer: &mut Vec<El>) {
    let Some(l) = s.screen.launcher() else {
        return;
    };
    if l.connection.is_none() || l.authentication_required || l.open_recent_menu.is_none() {
        return;
    }
    let waiting = !workspace::input_ready(s);
    let recents = recent::collect_recent_entries(s);
    for entry in &recents {
        let key = recent::path_menu_key(&entry.path);
        if l.open_recent_menu.as_deref() == Some(key.as_str()) {
            let (_trigger, popover) = build_recent_menu(s, entry, l.pending || waiting);
            layer.extend(popover);
            break;
        }
    }
}
