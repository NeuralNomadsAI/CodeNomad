//! Inline remote server connecting, approval, and sign-in controls rendered inside the Home
//! Recent tabs panel when a saved server is selected and not yet ready.
use crate::{
    State,
    launcher::{self, saved_server},
    screen,
    strings::t,
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, form_controls, launcher as theme,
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
    let host = host.trim_end_matches('.');
    host.eq_ignore_ascii_case("opentunnel.xyz")
        || (host.len() >= 15
            && host.as_bytes()[host.len() - 15..].eq_ignore_ascii_case(b".opentunnel.xyz"))
}

pub(super) fn approval_active(l: &launcher::Launcher) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        l.access_request.active()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = l;
        false
    }
}

pub(super) fn approval_blocks_switch(l: &launcher::Launcher) -> bool {
    #[cfg(not(target_arch = "wasm32"))]
    {
        l.access_request.active() && !l.access_request.cancellable()
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = l;
        false
    }
}

pub(in crate::launcher) fn needs_inline_panel(l: &launcher::Launcher) -> bool {
    l.saved_server.is_some()
        && (approval_active(l)
            || l.connection.is_none()
            || l.authentication_required
            || saved_server::can_forget(l))
}

pub(super) fn info_button(s: &State, selected: &saved_server::Selection, server_name: &str) -> El {
    let scope = s.input_scope.clone();
    let info_tip = format!("{server_name} — {}", selected.profile.base_url);
    theme::server_indicator(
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
    .key("saved-server-info")
}

fn connect_controls(
    s: &State,
    l: &launcher::Launcher,
    selected: &saved_server::Selection,
    busy: bool,
) -> El {
    let scope = s.input_scope.clone();
    let mut content = col().full_width().separate(Space::Sm);
    content = content.children(launcher::opencode_update::failure(l, &scope));
    if saved_server::secrets(l) {
        if supports_pairing_link(&selected.profile.base_url) {
            content = content.child(text(t("remoteBrowse.pairingLink"))).child(
                form_controls::build_text_input(
                    literal_field(&selected.pairing)
                        .label(t("remoteBrowse.pairingLink"))
                        .secure()
                        .disabled(busy)
                        .on_edit(screen::edit(&scope, screen::Editor::ServerPairing))
                        .on_submit(screen::action_tx(&scope, launcher::connect)),
                )
                .key("saved-server-pairing"),
            );
        }
        if !is_opentunnel(&selected.profile.base_url) {
            content = content
                .child(text(t("authRecovery.username")))
                .child(
                    form_controls::build_text_input(
                        literal_field(&selected.username)
                            .label(t("authRecovery.username"))
                            .disabled(busy)
                            .on_edit(screen::edit(&scope, screen::Editor::ServerUsername)),
                    )
                    .key("saved-server-username"),
                )
                .child(text(t("authRecovery.password")))
                .child(
                    form_controls::build_text_input(
                        literal_field(&l.password)
                            .label(t("authRecovery.password"))
                            .secure()
                            .disabled(busy)
                            .on_edit(screen::edit(&scope, screen::Editor::Password))
                            .on_submit(screen::action_tx(&scope, launcher::connect)),
                    )
                    .key("server-password"),
                );
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    if !l.access_request.active() && saved_server::can_request_access(l) {
        content = content.child(
            layout::button_tx(
                t("remoteControl.approval.request"),
                busy,
                screen::action_tx(&scope, saved_server::request_access),
            )
            .key("saved-server-request-device-access"),
        );
    }
    theme::remote_section(
        content.child(
            layout::action_row()
                .children(saved_server::can_forget(l).then(|| {
                    layout::button_tx(
                        t("rune.servers.forgetConnection"),
                        busy,
                        screen::action_tx(&scope, saved_server::forget),
                    )
                    .key("saved-server-forget-connection")
                }))
                .child(
                    layout::button_tx(
                        t("folderSelection.servers.dialog.connect"),
                        busy,
                        screen::action_tx(&scope, launcher::connect),
                    )
                    .key("connect"),
                ),
        ),
    )
}

pub(super) fn panel(
    s: &State,
    l: &launcher::Launcher,
    selected: &saved_server::Selection,
    busy: bool,
) -> El {
    #[cfg(not(target_arch = "wasm32"))]
    if l.access_request.active() {
        let scope = s.input_scope.clone();
        let mut section = col().full_width().separate(Space::Sm);
        if let Some(waiting_el) = l.access_request.waiting_view(screen::action(&scope, |s| {
            if let Some(l) = s.screen.launcher_mut() {
                l.access_request.toggle_info();
            }
        })) {
            section = section.child(waiting_el);
        }
        if l.access_request.cancellable() {
            section = section.child(
                layout::action_row().child(
                    layout::button_tx(
                        t("alertDialog.actions.cancel"),
                        false,
                        screen::action_tx(&scope, saved_server::back),
                    )
                    .key("saved-server-cancel-approval"),
                ),
            );
        }
        return theme::remote_section(section);
    }

    if l.saved_server_connecting {
        theme::remote_loading(t("authRecovery.pending"))
    } else {
        connect_controls(s, l, selected, busy)
    }
}
