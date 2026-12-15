use crate::{
    State,
    launcher::{self, recent},
    screen, settings,
    shell::{self, tab_rename, temporary},
    strings::{locale, t},
    workspace,
};
use codenomad_client::settings::servers::{RemoteServerProfile, same_destination};
use rune::{Cx, El, Tx, col, text};
use rune_theme_codenomad::{
    Space,
    action_menu::{self, MenuTrigger},
    form_controls, launcher as theme,
    layout::{self, Layout, literal_field},
    search_field::SearchField,
    shell::icons,
};
use std::rc::Rc;

mod remote;
#[cfg(test)]
pub(crate) mod sidecars_tests;
#[cfg(test)]
mod tests;

const GITHUB_URL: &str = "https://github.com/NeuralNomadsAI/CodeNomad";
const DISCORD_URL: &str =
    "https://discord.com/channels/1391832426048651334/1458412028325793887/1464701235683917945";

fn escape(s: &mut State, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    if event.key != rune::Key::Escape || event.mods != rune::Mods::default() {
        return false;
    }
    if let Some(l) = s.screen.launcher_mut()
        && !remote::needs_inline_panel(l)
        && !l.recent_query.text.is_empty()
    {
        if !tx.key_repeat() {
            l.recent_query = rune::TextEdit::new("");
            tx.focus("recent-filter", tx.focus_visible());
        }
        return true;
    }
    launcher::saved_server::escape(s, event, tx)
}

pub(super) fn still_saved(s: &State, profile: &RemoteServerProfile) -> bool {
    s.screen
        .launcher()
        .is_some_and(|l| saved_servers_supported(s, l))
        && settings::remote_servers_snapshot(s)
            .iter()
            .any(|saved| same_destination(saved, profile))
}

// A source can change between rendering and dispatch without replacing the screen.
fn switch_action(
    scope: &Rc<()>,
    l: &launcher::Launcher,
    run: impl Fn(&mut State, &mut Tx) + 'static,
) -> impl Fn(&mut State, &mut Tx) + 'static {
    let generation = l.connection_generation();
    let device = l.device_tabs.selected.clone();
    screen::action_tx(scope, move |s, tx| {
        if let Some(l) = s.screen.launcher()
            && l.connection_generation() == generation
            && l.device_tabs.selected == device
        {
            run(s, tx);
        }
    })
}

fn source_action(
    scope: &Rc<()>,
    l: &launcher::Launcher,
    run: impl Fn(&mut State, &mut Tx) + 'static,
) -> impl Fn(&mut State, &mut Tx) + 'static {
    switch_action(scope, l, move |s, tx| {
        if let Some(l) = s.screen.launcher()
            && l.connection.is_some()
            && !l.authentication_required
            && l.saved_server
                .as_ref()
                .is_none_or(|selected| still_saved(s, &selected.profile))
            && l.device_tabs.selected.as_ref().is_none_or(|id| {
                super::device_tabs::devices(s, l)
                    .iter()
                    .any(|d| d.id == *id && d.home == l.saved_server.is_none())
            })
        {
            run(s, tx);
        }
    })
}

fn build_recent_menu(s: &State, entry: &recent::RecentEntry, disabled: bool) -> (El, Option<El>) {
    let Some(l) = s.screen.launcher() else {
        return (rune::el(), None);
    };
    let scope = s.input_scope.clone();
    let key = entry.menu_key();
    let label = format!(
        "{} · {}",
        t("folderSelection.recent.actions"),
        entry.display_name
    );
    let trigger_key = format!("{key}:trigger");

    let items = match &entry.kind {
        recent::RecentKind::Device(target) => {
            if l.device_tabs.selected.is_some() {
                return (rune::el(), None);
            }
            let id = target.key.clone();
            let mut item = action_menu::Item::new(
                "remove",
                t("folderSelection.recent.remove"),
                source_action(&scope, l, move |s, tx| {
                    super::device_tabs::remove(s, &id, tx)
                }),
            );
            item.icon = Some(Rc::new(|| action_menu::item_icon(&theme::TRASH)));
            item.disabled = disabled;
            let mut items = Vec::new();
            if !target.sidecar {
                let id = target.key.clone();
                let tab = entry.open_tab_key.clone();
                let seed = entry.display_name.clone();
                let mut rename = action_menu::Item::new(
                    "rename",
                    t("folderSelection.recent.rename"),
                    source_action(&scope, l, move |s, tx| {
                        tab_rename::open_for_device(
                            s,
                            &id,
                            tab.clone(),
                            &seed,
                            trigger_key.clone(),
                            tx,
                        );
                    }),
                );
                rename.icon = Some(Rc::new(|| action_menu::item_icon(&icons::PENCIL)));
                rename.disabled = disabled;
                items.push(Rc::new(rename));
            }
            items.push(Rc::new(item));
            items
        }
        recent::RecentKind::Folder => {
            let rename_path = entry.path.clone();
            let rename_seed = entry.display_name.clone();
            let rename_return = trigger_key;
            let mut rename_item = action_menu::Item::new(
                "rename",
                t("folderSelection.recent.rename"),
                source_action(&scope, l, move |s, tx| {
                    tab_rename::open_for_folder(
                        s,
                        &rename_path,
                        &rename_seed,
                        Some(rename_return.clone()),
                        tx,
                    );
                }),
            );
            rename_item.icon = Some(Rc::new(|| action_menu::item_icon(&icons::PENCIL)));
            rename_item.disabled = disabled;

            let remove_path = entry.path.clone();
            let mut remove_item = action_menu::Item::new(
                "remove",
                t("folderSelection.recent.remove"),
                source_action(&scope, l, move |s, tx| {
                    launcher::remove_recent(s, &remove_path, tx);
                }),
            );
            remove_item.icon = Some(Rc::new(|| action_menu::item_icon(&theme::TRASH)));
            remove_item.disabled = disabled;
            vec![Rc::new(rename_item), Rc::new(remove_item)]
        }
        recent::RecentKind::SideCar(sidecar) => {
            let remove_id = sidecar.id.clone();
            let mut remove_item = action_menu::Item::new(
                "remove",
                t("folderSelection.recent.remove"),
                source_action(&scope, l, move |s, tx| {
                    launcher::remove_sidecar_recent(s, &remove_id, tx);
                }),
            );
            remove_item.icon = Some(Rc::new(|| action_menu::item_icon(&theme::TRASH)));
            remove_item.disabled = disabled;
            vec![Rc::new(remove_item)]
        }
    };

    let mut menu = action_menu::Menu::new(&key, &label, items);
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

    let address_input = form_controls::build_text_input(
        literal_field(&l.address)
            .disabled(address_disabled)
            .label(address_label)
            .input_mode(rune::InputMode::Url)
            .on_edit(screen::edit(&scope, screen::Editor::Address))
            .on_submit(screen::action_tx(&scope, launcher::connect)),
    )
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
            form_controls::build_text_input(
                literal_field(&l.password)
                    .label(t("authRecovery.password"))
                    .secure()
                    .autofill(rune::Autofill::CurrentPassword)
                    .on_edit(screen::edit(&scope, screen::Editor::Password))
                    .on_submit(screen::action_tx(&scope, launcher::connect)),
            )
            .key("server-password"),
        );
    }
    let actions = layout::action_row().separate(Space::Sm).child(
        layout::button_tx(
            t("folderSelection.servers.dialog.connect"),
            action_busy,
            screen::action_tx(&scope, launcher::connect),
        )
        .key("connect"),
    );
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

/// The local/primary host computer as an icon and name (used for the permanent first source row
/// even while a saved remote server is selected).
fn local_source_display(l: &launcher::Launcher) -> (&'static theme::SourceIcon, String) {
    host_display(
        launcher::saved_server::host(l),
        launcher::saved_server::host_version_meta(l).and_then(|meta| meta.local_request),
    )
}

pub(crate) fn host_display(
    host: Option<&crate::backend::Backend>,
    local_request: Option<bool>,
) -> (&'static theme::SourceIcon, String) {
    let host_paired = host.is_some_and(|backend| backend.client.is_paired_device());
    let host_remote = match local_request {
        Some(local) => !local,
        None => {
            host.is_some_and(|backend| !codenomad_client::http::is_loopback_http_url(&backend.base))
        }
    };
    if host_paired {
        (
            &theme::MONITOR_SMARTPHONE,
            t("folderSelection.browseMenu.pairedComputer").to_owned(),
        )
    } else if host_remote {
        (
            &theme::LAPTOP,
            t("folderSelection.browseMenu.remoteComputer").to_owned(),
        )
    } else {
        (
            &theme::LAPTOP,
            t("folderSelection.browseMenu.thisComputer").to_owned(),
        )
    }
}

/// The computer whose folders and recents this launcher targets: a selected saved server profile,
/// the computer a paired device remote-controls, a remote computer, or this one.
fn source_display(s: &State, l: &launcher::Launcher) -> (&'static theme::SourceIcon, String) {
    if let Some(selected) = l.saved_server.as_ref() {
        let all_servers = settings::remote_servers_snapshot(s);
        let name =
            codenomad_client::settings::servers::display_name(&selected.profile, &all_servers);
        (&theme::SERVER, name)
    } else {
        local_source_display(l)
    }
}

pub(super) fn saved_servers_supported(s: &State, l: &launcher::Launcher) -> bool {
    (l.saved_server.is_some() || !l.authentication_required)
        && settings::multi_backend(s)
        && launcher::saved_server::has_restorable_home(l)
        && launcher::saved_server::host(l).is_some_and(|backend| {
            settings::ServerOwner::backend_verified(backend)
                && (backend.client.server_identity().is_none()
                    || backend.client.supports("saved-profile-open"))
        })
        && launcher::saved_server::host_version_meta(l)
            .is_some_and(launcher::VersionMeta::allows_saved_profile_open)
}

fn server_add_supported(s: &State, l: &launcher::Launcher) -> bool {
    (l.saved_server.is_some() || !l.authentication_required)
        && settings::multi_backend(s)
        && launcher::saved_server::host(l).is_some_and(settings::ServerOwner::backend_verified)
        && launcher::saved_server::host_version_meta(l)
            .is_some_and(launcher::VersionMeta::allows_server_add)
}

fn select_server(s: &mut State, profile: &RemoteServerProfile, browse: bool, tx: &mut Tx) {
    let Some(l) = s.screen.launcher() else { return };
    if !still_saved(s, profile) {
        return;
    }
    let same_server = l
        .saved_server
        .as_ref()
        .is_some_and(|p| same_destination(&p.profile, profile));
    let connected = same_server && !remote::needs_inline_panel(l);
    let allow = launcher::server_add::secret_entry_allowed(l);
    if same_server && l.device_tabs.selected.is_some() {
        launcher::saved_server::select_device(s, None, tx);
        if !browse {
            return;
        }
    }
    if connected {
        launcher::browse(s, tx);
    } else {
        launcher::saved_server::select_for(s, profile.clone(), allow, browse, tx);
    }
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
    let hero = hero_section(s);

    let status = if l.saved_server.is_none() && (busy || l.error.is_some()) {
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
        let label =
            launcher::saved_server::host_version_meta(l).and_then(recent::format_version_pill);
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

    if l.saved_server.is_none() && (l.connection.is_none() || l.authentication_required) {
        let card = theme::card(
            "launcher-connect-card",
            t("folderSelection.servers.dialog.title"),
            t("folderSelection.servers.dialog.title"),
            None,
            None,
            connect_form(s, l, busy),
            None,
            false,
        );
        return theme::shell(
            stacked,
            None,
            hero,
            theme::single_column(card),
            status,
            version_footer,
        )
        .on_key(launcher::saved_server::escape);
    }

    let remote = l.saved_server.as_ref();
    let switch_blocked =
        waiting || remote::approval_blocks_switch(l) || (busy && !l.saved_server_connecting);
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
            switch_blocked || !temporary::can_create(s),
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
            switch_blocked,
            screen::action_tx(&scope, |s, tx| {
                let _ = launcher::clone::open(s, tx);
            }),
        )
    });
    let top_actions = (temp_action.is_some() || clone_action.is_some())
        .then(|| theme::top_actions(clone_action, temp_action));

    let saved_servers = if saved_servers_supported(s, l) {
        settings::remote_servers_snapshot(s)
    } else {
        Vec::new()
    };
    let sidecars_supported =
        launcher::saved_server::host(l).is_some_and(|host| host.client.supports("sidecars"));
    let (local_icon, local_label) = local_source_display(l);
    let devices = super::device_tabs::devices(s, l);
    let (phones, server_phones) = devices.split_at(devices.partition_point(|device| device.home));
    let selected_device = devices.iter().find(|device| {
        l.device_tabs.selected.as_ref() == Some(&device.id) && device.home == remote.is_none()
    });
    let (source_icon, source_label) = if let Some(device) = selected_device {
        (&theme::MONITOR_SMARTPHONE, device.label.clone())
    } else {
        source_display(s, l)
    };
    let browse_folder_label = t("hotkeys.action.browse-folder");
    let browse_folder_help = settings::with_shortcut_label(s, browse_folder_label, "browse-folder");
    let device_row = |device: &super::device_tabs::Device| {
        let id = device.id.clone();
        let home = device.home;
        theme::source_row(
            &format!("launcher-device-{id}"),
            &theme::MONITOR_SMARTPHONE,
            &device.label,
            None,
            None,
            l.device_tabs.selected.as_ref() == Some(&id),
            None,
            switch_blocked || l.project.is_some(),
            switch_action(&scope, l, move |s, tx| {
                let Some(l) = s.screen.launcher() else { return };
                if !super::device_tabs::devices(s, l)
                    .iter()
                    .any(|d| d.id == id && d.home == home)
                {
                    return;
                }
                let ready = if home {
                    launcher::saved_server::use_home(s, tx)
                } else {
                    l.saved_server
                        .as_ref()
                        .is_some_and(|selected| still_saved(s, &selected.profile))
                };
                if ready {
                    launcher::saved_server::select_device(s, Some(&id), tx);
                }
            }),
        )
    };
    let (browse_count, browse_body) = {
        let count = Some(recent::format_item_count(
            1 + saved_servers.len() + phones.len(),
        ));
        let local_selected = remote.is_none() && selected_device.is_none();
        let local_trailing = theme::source_folder_action(
            "browse-folders",
            browse_folder_label,
            if remote.is_none() {
                browse_folder_help.clone()
            } else {
                browse_folder_label.to_owned()
            },
            switch_blocked,
            switch_action(&scope, l, |s, tx| {
                if launcher::saved_server::use_home(s, tx) {
                    launcher::browse(s, tx);
                }
            }),
        );
        let local_help = if local_selected {
            Some(settings::with_shortcut_label(
                s,
                &local_label,
                "browse-folder",
            ))
        } else {
            Some(local_label.clone())
        };
        let local_disabled = if local_selected {
            l.pending || waiting
        } else {
            switch_blocked || l.project.is_some()
        };
        let mut body = col().full_width().child(theme::source_row(
            "browse",
            local_icon,
            &local_label,
            None,
            local_help,
            local_selected,
            Some(local_trailing),
            local_disabled,
            switch_action(&scope, l, move |s, tx| {
                if s.screen
                    .launcher()
                    .is_some_and(|l| l.saved_server.is_some())
                {
                    launcher::saved_server::back(s, tx);
                } else if s
                    .screen
                    .launcher()
                    .is_some_and(|l| l.device_tabs.selected.is_some())
                {
                    launcher::saved_server::select_device(s, None, tx);
                } else {
                    launcher::browse(s, tx);
                }
            }),
        ));
        for profile in &saved_servers {
            let name = codenomad_client::settings::servers::display_name(profile, &saved_servers);
            let is_selected = remote.is_some_and(|sel| same_destination(&sel.profile, profile));
            let is_connecting = is_selected
                && l.saved_server_connecting
                && (l.connection.is_none()
                    || l.authentication_required
                    || remote::approval_active(l));
            let a11y_label = rune_theme_codenomad::catalogue::format(
                locale(),
                "folderSelection.remoteProject.openProject",
                &[("name", name.as_str())],
            );
            let row_key = format!("launcher-saved-server-{}", profile.id);
            let tooltip = format!("{name} — {}", profile.base_url);
            let row_disabled = if is_selected {
                waiting || is_connecting || (selected_device.is_none() && l.pending)
            } else {
                switch_blocked || l.project.is_some()
            };
            let folder_target = profile.clone();
            let trailing = theme::source_folder_action(
                &format!("{row_key}-browse"),
                browse_folder_label,
                if is_selected {
                    browse_folder_help.clone()
                } else {
                    browse_folder_label.to_owned()
                },
                row_disabled || (is_selected && remote::needs_inline_panel(l)),
                switch_action(&scope, l, move |s, tx| {
                    select_server(s, &folder_target, true, tx);
                }),
            );
            let target = profile.clone();
            body = body.child(theme::source_row(
                &row_key,
                &theme::SERVER,
                &name,
                Some(&a11y_label),
                Some(tooltip),
                is_selected && selected_device.is_none(),
                Some(trailing),
                row_disabled,
                switch_action(&scope, l, move |s, tx| {
                    select_server(s, &target, false, tx);
                }),
            ));
        }
        (count, body.children(phones.iter().map(device_row)))
    };
    let stacked_metrics = theme::measure_stacked(
        cx,
        stacked,
        sidecars_supported,
        l.server_add.browse_height_hold(),
    );
    let browse_toolbar = server_add_supported(s, l).then(|| {
        theme::section_padding(launcher::server_add::view(
            s,
            switch_blocked,
            stacked_metrics.browse_height,
        ))
    });
    let browse_footer = sidecars_supported.then(|| {
        col()
            .full_width()
            .child(theme::source_separator())
            .child(theme::browse_row(
                "launcher-browse-sidecars",
                &theme::GLOBE,
                t("settings.nav.sidecars"),
                None,
                None,
                switch_blocked,
                switch_action(&scope, l, |s, _| {
                    launcher::meta::invalidate_sidecar_access(s);
                    settings::open_sidecars(s);
                }),
            ))
    });

    let browse_card = theme::card_with_toolbar(
        theme::BROWSE_CARD_KEY,
        t("folderSelection.browseMenu.title"),
        t("folderSelection.browseMenu.title"),
        browse_count,
        None,
        browse_toolbar,
        browse_body,
        browse_footer,
        true,
    );

    // Right card: Recent tabs (or inline connecting/approval/sign-in controls for the selected
    // saved server while the left Sources list remains interactive).
    let remote_inline = remote.filter(|_| remote::needs_inline_panel(l));
    let history_failed = remote.is_some() && l.remote_recents.failed;
    let retry_sidecar = launcher::remote_sidecars::can_retry(l);
    let retry = (remote_inline.is_none() && (l.projects_stale || history_failed || retry_sidecar))
        .then(|| {
            theme::subtle_button(
                "refresh-projects",
                t("sessionList.loadError.retry"),
                l.pending
                    || (!retry_sidecar
                        && (l.projects_refresh.is_some() || l.remote_recents.flight.is_some()))
                    || waiting,
                source_action(&scope, l, move |s, tx| {
                    if retry_sidecar {
                        launcher::remote_sidecars::retry_open(s, tx);
                    } else {
                        launcher::refresh_projects(s);
                    }
                }),
            )
        });
    let indicator = match (remote, selected_device) {
        (Some(server), None) => remote::info_button(s, server, &source_label),
        _ => theme::source_indicator(source_icon, &source_label),
    };
    let recent_header_right = Some(theme::recent_header_right(retry, indicator));

    let (recent_count, recent_toolbar, recent_body) = if let Some(selected) = remote_inline {
        (None, None, remote::panel(s, l, selected, busy))
    } else {
        let all_recents = recent::collect_recent_entries(s);
        let has_recents = !all_recents.is_empty();
        let recents: Vec<_> = all_recents
            .into_iter()
            .filter(|entry| {
                let host = match &entry.kind {
                    recent::RecentKind::Device(target) => target.source.as_str(),
                    _ => "",
                };
                recent::matches_query(
                    &l.recent_query.text,
                    &[&entry.display_name, &entry.path, &entry.display_path, host],
                )
            })
            .collect();
        let count = Some(recent::format_item_count(recents.len()));
        let now_ms = recent::now_epoch_ms();
        let source_prefix = format!("{source_label} ·");
        let recent_disabled =
            l.pending || waiting || l.connection.is_none() || l.authentication_required;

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
                    })
                    .on_key({
                        let scope = scope.clone();
                        move |s: &mut State, event, tx| {
                            if event.key == rune::Key::Escape
                                && event.mods == rune::Mods::default()
                                && s.current_scope(&scope)
                                && let Some(l) = s.screen.launcher_mut()
                                && !l.recent_query.text.is_empty()
                            {
                                if !tx.key_repeat() {
                                    l.recent_query = rune::TextEdit::new("");
                                    tx.focus("recent-filter", tx.focus_visible());
                                }
                                return true;
                            }
                            false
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
        let remote_err = remote
            .and(l.error)
            .map(|error| theme::remote_error(t(error)));
        let content = if !has_recents {
            let browse_btn = theme::browse_folders_button(
                "recent-empty-browse",
                browse_folder_label,
                browse_folder_help,
                recent_disabled,
                source_action(&scope, l, launcher::browse),
            );
            let message = if history_failed {
                t("integrations.line.failed")
            } else {
                t("newInstanceLauncher.empty")
            };
            theme::recent_empty_state(message, Some(browse_btn))
        } else if recents.is_empty() {
            rune_theme_codenomad::feedback::EmptyState::row(t("newInstanceLauncher.noMatch"))
                .pad(Space::Lg)
                .centered()
                .build()
        } else {
            let mut list = col().full_width().role("list");
            let sidecar_content_allowed = launcher::remote_sidecars::content_allowed(s);
            for entry in &recents {
                let primary_key = entry.row_key();
                // A saved destination reached from Home checks its own catalogue after connecting.
                let (needs_catalog, profile_id) = match &entry.kind {
                    recent::RecentKind::Folder => (false, None),
                    recent::RecentKind::SideCar(_) => (true, None),
                    recent::RecentKind::Device(target) if !target.profile.is_empty() => {
                        (target.sidecar && remote.is_some(), Some(&target.profile))
                    }
                    recent::RecentKind::Device(target) => (target.sidecar, None),
                };
                let destination = profile_id
                    .and_then(|id| saved_servers.iter().find(|p| &p.id == id))
                    .cloned();
                let open_disabled = recent_disabled
                    || (profile_id.is_some() && destination.is_none())
                    || (needs_catalog && !sidecar_content_allowed);
                let can_open = move |s: &State| {
                    destination
                        .as_ref()
                        .is_none_or(|profile| still_saved(s, profile))
                        && (!needs_catalog || launcher::remote_sidecars::content_allowed(s))
                };
                let rel = entry
                    .last_accessed
                    .map(|ts| recent::format_relative_time(ts, now_ms));
                let open_badge = entry.open_tab_key.as_ref().map(|tab_key| {
                    let target = tab_key.clone();
                    let can_open = can_open.clone();
                    let badge_a11y = format!(
                        "{} · {}",
                        t("folderSelection.recent.switchToOpenProject"),
                        entry.display_name
                    );
                    theme::open_badge_button(
                        &entry.open_badge_key(),
                        t("folderSelection.recent.openBadge"),
                        &badge_a11y,
                        t("folderSelection.recent.switchToOpenProject"),
                        open_disabled,
                        source_action(&scope, l, move |s, tx| {
                            if can_open(s) {
                                workspace::select(s, &target, tx);
                            }
                        }),
                    )
                });
                let open_elsewhere = entry
                    .open_elsewhere
                    .then(|| t("folderSelection.recent.openElsewhere"));
                let (trigger, _popover) = build_recent_menu(s, entry, recent_disabled);
                let row = match &entry.kind {
                    recent::RecentKind::Device(target) => {
                        let label = format!(
                            "{} · {} · {}",
                            entry.display_name, target.source, entry.display_path
                        );
                        let prefix = format!("{} ·", target.source);
                        let glyph = if target.sidecar {
                            &theme::GLOBE
                        } else if target.profile.is_empty() {
                            &theme::FOLDER
                        } else {
                            &theme::SERVER
                        };
                        let target = target.clone();
                        theme::recent_row(
                            &primary_key,
                            glyph,
                            &entry.display_name,
                            Some(&prefix),
                            &entry.display_path,
                            !target.sidecar,
                            rel.as_deref(),
                            open_badge,
                            open_elsewhere,
                            trigger,
                            &label,
                            open_disabled,
                            source_action(&scope, l, move |s, tx| {
                                if can_open(s) {
                                    super::remote_sidecars::open_device(s, target.clone(), tx);
                                }
                            }),
                        )
                    }
                    recent::RecentKind::Folder => {
                        let a11y_label = format!("{} · {}", entry.display_name, entry.display_path);
                        let open_path = entry.path.clone();
                        theme::recent_row(
                            &primary_key,
                            if remote.is_some() {
                                &theme::SERVER
                            } else {
                                &theme::FOLDER
                            },
                            &entry.display_name,
                            Some(&source_prefix),
                            &entry.display_path,
                            true,
                            rel.as_deref(),
                            open_badge,
                            open_elsewhere,
                            trigger,
                            &a11y_label,
                            recent_disabled,
                            source_action(&scope, l, move |s, tx| {
                                launcher::choose_project(s, &open_path, tx);
                            }),
                        )
                    }
                    recent::RecentKind::SideCar(sidecar) => {
                        let subtitle = if sidecar.status.is_running() {
                            entry.display_path.clone()
                        } else {
                            format!("{} · {}", entry.display_path, t("sidecars.status.stopped"))
                        };
                        let a11y_label = format!("{} · {}", entry.display_name, subtitle);
                        let id = sidecar.id.clone();
                        theme::recent_row(
                            &primary_key,
                            &theme::GLOBE,
                            &entry.display_name,
                            None,
                            &subtitle,
                            false,
                            rel.as_deref(),
                            open_badge,
                            None,
                            trigger,
                            &a11y_label,
                            open_disabled || !sidecar.status.is_running(),
                            source_action(&scope, l, move |s, tx| {
                                launcher::remote_sidecars::open_recent_by_id(s, &id, tx);
                            }),
                        )
                    }
                };
                list = list.child(row);
            }
            list
        };
        let body = if !server_phones.is_empty()
            && selected_device.is_none()
            && l.recent_query.text.trim().is_empty()
        {
            col()
                .full_width()
                .children(remote_err)
                .children(server_phones.iter().map(device_row))
                .child(content)
        } else if let Some(err) = remote_err {
            col().full_width().child(err).child(content)
        } else {
            content
        };
        (count, recent_filter, body)
    };

    let recent_card = theme::card_with_toolbar(
        theme::RECENT_CARD_KEY,
        t("newInstanceLauncher.recentTitle"),
        t("newInstanceLauncher.recentTitle"),
        recent_count,
        recent_header_right,
        recent_toolbar,
        recent_body,
        None,
        true,
    );

    theme::shell(
        stacked,
        top_actions,
        hero,
        theme::columns(stacked, stacked_metrics, browse_card, recent_card),
        status,
        version_footer,
    )
    .on_key(escape)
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
        let key = entry.menu_key();
        if l.open_recent_menu.as_deref() == Some(key.as_str()) {
            let (_trigger, popover) = build_recent_menu(s, entry, l.pending || waiting);
            layer.extend(popover);
            break;
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) fn browsing_studio() -> (State, sidecars_tests::CrudMockServer) {
    let server = sidecars_tests::CrudMockServer::start(vec![]);
    let mut s = tests::connected_home_state();
    settings::fixture_state(
        &mut s,
        serde_json::json!({"remoteServers":[{
            "id":"studio", "name":"Studio", "baseUrl":"https://studio.example"
        }]}),
    );
    let profile = settings::remote_servers_snapshot(&s).remove(0);
    let backend = crate::platform::block_on(codenomad_client::settings::servers::admit_profile(
        &server.backend,
        &profile,
    ))
    .unwrap();
    let l = s.screen.launcher_mut().unwrap();
    l.connection = Some(server.backend.clone());
    l.server_id = Some("srv-crud".into());
    l.version_meta = Some(launcher::VersionMeta::fixture_local_servers());
    let selection = launcher::saved_server::Selection::fixture_connected(
        profile,
        backend,
        "srv-remote-crud".into(),
    );
    assert!(launcher::saved_server::activate(l, Some(selection)));
    (s, server)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn device_menu_rename_keeps_remote_recents_untouched_with_or_without_an_open_tab() {
    let (mut s, _server) = browsing_studio();
    let l = s.screen.launcher().unwrap();
    let history = l.saved_server.as_ref().unwrap().recent_folders.clone();
    *history.lock().unwrap() = launcher::remote_recents::snapshot(serde_json::json!({
        "recentFolders":[{"path":"/open","projectName":"Remote"},{"path":"/closed","projectName":"Remote"}]
    }));
    for path in ["/open", "/closed"] {
        launcher::menus::remember_recent(&mut s, path, 123);
    }
    let project = crate::catalog::Project {
        id: "studio-project".into(),
        path: "/open".into(),
        temporary: false,
    };
    s.screen.launcher_mut().unwrap().project = Some(project.clone());
    workspace::opened(&mut s, &project);
    let mut rt = rune::Runtime::new(s, crate::view, (1120.0, 760.0), rune::Env::default());
    rt.update(workspace::new_tab);
    rt.frame(0.0);
    rt.frame(0.02);
    for (path, name) in [("/closed", "Closed device"), ("/open", "Open device")] {
        let entry = recent::collect_recent_entries(&rt.state)
            .into_iter()
            .find(|e| e.path == path)
            .unwrap();
        assert_eq!(entry.open_tab_key.is_some(), path == "/open");
        for action in ["trigger", "item:rename"] {
            let (x, y) = rt.find(&format!("{}:{action}", entry.menu_key())).unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
        }
        rt.update(|s, tx| {
            action_menu::poll(s, launcher::recent_menu_state, tx);
        });
        rt.frame(0.02);
        assert!(tab_rename::is_open(&rt.state));
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(name.into()),
            mods: Default::default(),
        });
        rt.frame(0.02);
        rt.update(tab_rename::commit);
        rt.frame(0.02);
        assert!(
            recent::collect_recent_entries(&rt.state)
                .iter()
                .any(|e| e.path == path && e.display_name == name)
        );
        if let Some(tab) = entry.open_tab_key {
            assert!(
                rt.state
                    .workspace
                    .as_ref()
                    .unwrap()
                    .inactive_recent_target(&tab)
                    .is_some()
            );
            assert_eq!(
                workspace::tab_rename_seed(&rt.state, &tab).as_deref(),
                Some(name)
            );
        }
        assert!(rt.state.screen.launcher().unwrap().recent_writes.is_empty());
    }
    assert!(
        history
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .folders
            .iter()
            .all(|row| row["projectName"] == "Remote")
    );
}
