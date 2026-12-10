//! Inline remote server browser rendered inside the Home Browse card when a saved server is active.
use crate::{
    State,
    backend::Backend,
    components::button_tx,
    launcher::{self, saved_server},
    screen,
    strings::t,
};
use codenomad_client::sidecars::SideCar;
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, field_kit, info_trigger, launcher as theme,
    layout::{self, Layout, literal_field},
};

fn supports_pairing_link(base_url: &str) -> bool {
    url::Url::parse(base_url.trim()).ok().is_some_and(|parsed| {
        parsed.scheme().eq_ignore_ascii_case("https") && parsed.host_str().is_some()
    })
}

fn is_opentunnel(base_url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(base_url.trim()) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    lower == "opentunnel.xyz" || lower.ends_with(".opentunnel.xyz")
}

fn connect_controls(
    s: &State,
    l: &launcher::Launcher,
    selected: &saved_server::Selection,
    busy: bool,
) -> El {
    let scope = s.input_scope.clone();
    let mut content = col().full_width().separate(Space::Sm);
    if let Some(error) = l.error {
        content = content.child(rune_theme_codenomad::feedback::inline_error(t(error)));
    }
    if saved_server::secrets(l) {
        if supports_pairing_link(&selected.profile.base_url) {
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
        if !is_opentunnel(&selected.profile.base_url) {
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
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    if !l.access_request.active() && saved_server::can_request_access(l) {
        content = content.child(button_tx(
            "saved-server-request-device-access",
            t("remoteControl.approval.request"),
            busy,
            screen::action_tx(&scope, saved_server::request_access),
        ));
    }
    theme::remote_section(
        content.child(
            layout::action_row()
                .children(saved_server::can_forget(l).then(|| {
                    button_tx(
                        "saved-server-forget-connection",
                        t("rune.servers.forgetConnection"),
                        busy,
                        screen::action_tx(&scope, saved_server::forget),
                    )
                }))
                .child(button_tx(
                    "connect",
                    t("folderSelection.servers.dialog.connect"),
                    busy,
                    screen::action_tx(&scope, launcher::connect),
                )),
        ),
    )
}

pub(super) fn view(
    s: &State,
    l: &launcher::Launcher,
    selected: &saved_server::Selection,
    server_name: &str,
    remote_sidecars: &[(SideCar, Backend)],
    busy: bool,
    waiting: bool,
) -> El {
    let scope = s.input_scope.clone();
    #[cfg(not(target_arch = "wasm32"))]
    let (approval_active, approval_cancellable) =
        (l.access_request.active(), l.access_request.cancellable());
    #[cfg(target_arch = "wasm32")]
    let (approval_active, approval_cancellable) = (false, false);

    let back_label = t(if approval_cancellable {
        "alertDialog.actions.cancel"
    } else {
        "remoteBrowse.back"
    });
    let back_disabled =
        busy && (!l.saved_server_connecting || (approval_active && !approval_cancellable));
    let info_tip = format!("{server_name} — {}", selected.profile.base_url);
    let info_button = info_trigger::tip(
        server_name,
        &info_tip,
        selected.info_open,
        screen::action(&scope, |s| {
            if let Some(selected) = s
                .screen
                .launcher_mut()
                .and_then(|l| l.saved_server.as_mut())
            {
                selected.info_open = !selected.info_open;
            }
        }),
    )
    .key("saved-server-info");

    let mut body = col().full_width().child(theme::remote_navigation_header(
        "saved-server-back",
        back_label,
        back_disabled,
        screen::action_tx(&scope, saved_server::back),
        server_name,
        info_button,
    ));

    #[cfg(not(target_arch = "wasm32"))]
    if approval_active {
        let mut section = col().full_width().separate(Space::Sm);
        if let Some(waiting_el) = l.access_request.waiting_view(screen::action(&scope, |s| {
            if let Some(l) = s.screen.launcher_mut() {
                l.access_request.toggle_info();
            }
        })) {
            section = section.child(waiting_el);
        }
        if approval_cancellable {
            section = section.child(layout::action_row().child(button_tx(
                "saved-server-cancel-approval",
                t("alertDialog.actions.cancel"),
                false,
                screen::action_tx(&scope, saved_server::back),
            )));
        }
        body = body.child(theme::remote_section(section));
        return body;
    }

    if l.connection.is_none() || l.authentication_required || saved_server::can_forget(l) {
        return if l.saved_server_connecting {
            body.child(theme::remote_loading(t("authRecovery.pending")))
        } else {
            body.child(connect_controls(s, l, selected, busy))
        };
    }

    if let Some(error) = l.error {
        body = body.child(theme::remote_error(t(error)));
    }
    let folders_loading = l.folders.is_loading();
    if l.folders.listing().is_none() && folders_loading {
        return body.child(theme::remote_loading(t("authRecovery.pending")));
    }
    let row_busy = busy || waiting || folders_loading;
    if l.folders.failed() {
        body = body
            .child(theme::remote_error(t(
                "directoryBrowser.load.errorFallback",
            )))
            .child(theme::browse_row(
                "saved-server-retry",
                &theme::REFRESH_CW,
                t("filesystemBrowser.actions.retry"),
                None,
                None,
                row_busy,
                screen::action_tx(&scope, launcher::folders::retry),
            ));
        if l.folders.requested_non_root() {
            body = body.child(theme::browse_row(
                "saved-server-root",
                &theme::SERVER,
                t("remoteBrowse.serverRoot"),
                None,
                None,
                row_busy,
                screen::action_tx(&scope, launcher::folders::go_to_root),
            ));
        }
    }
    if busy || folders_loading {
        body = body.child(theme::remote_loading(t("authRecovery.pending")));
    }

    let trimmed = l.folder.text.trim();
    let can_open = !trimmed.is_empty() && !l.folders.is_drives_path(trimmed);
    let label = t("directoryBrowser.currentFolder.inputAriaLabel");
    let input = literal_field(&l.folder)
        .label(label)
        .disabled(busy || waiting)
        .on_edit(screen::edit(&scope, screen::Editor::Folder))
        .on_submit(screen::action_tx(&scope, |s, tx| {
            let can = s.screen.launcher().is_some_and(|l| {
                let text = l.folder.text.trim();
                !text.is_empty() && !l.folders.is_drives_path(text)
            });
            if can {
                launcher::open(s, tx);
            }
        }));
    body = body
        .child(theme::remote_address_row(
            input,
            "saved-server-folder",
            l.folder.focused,
            "saved-server-open-folder",
            t("directoryBrowser.openCurrent"),
            busy || waiting || !can_open,
            screen::action_tx(&scope, launcher::open),
        ))
        .children(launcher::folders::remote_rows(l, &scope, row_busy));

    for (sidecar, server) in remote_sidecars {
        let status_key = match sidecar.status {
            codenomad_client::sidecars::SideCarStatus::Running => "sidecars.status.running",
            codenomad_client::sidecars::SideCarStatus::Stopped => "sidecars.status.stopped",
        };
        let row_key = format!("launcher-remote-sidecar-{}", sidecar.id);
        let row_disabled = l.pending || waiting || !sidecar.status.is_running();
        let open_target = sidecar.clone();
        let server = server.clone();
        body = body.child(theme::browse_row(
            &row_key,
            &theme::GLOBE,
            &sidecar.name,
            Some(t(status_key)),
            None,
            row_disabled,
            screen::action_tx(&scope, move |s, tx| {
                crate::workspace::open_remote_sidecar_in_tab(
                    s,
                    open_target.clone(),
                    server.clone(),
                    tx,
                );
            }),
        ));
    }

    body
}
