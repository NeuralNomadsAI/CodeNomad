//! View builder for Settings -> Remote Access.
use super::{Action, Mutation, Remote, approval, can_stop, device_actions, pairing_view};
use crate::{
    settings::{Preferences, ServerOwner, opencode::remote::ServersSupport},
    strings::t,
};
use codenomad_client::settings::remote::TunnelState;
use rune::{El, col};
use rune_theme_codenomad::{
    Space, info_trigger,
    layout::{self, Layout},
    settings as chrome,
};
use std::{cell::RefCell, rc::Rc};

impl Remote {
    pub fn view_gated<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        host_ready: bool,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Self>,
        approval_access: fn(&mut S) -> Option<&mut Self>,
        edit: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        let is_local = self.server.is_local();
        let busy = self.flight.is_some() || !self.detached_mutations.is_empty();
        let starting = self.starting.is_some();
        let available = host_ready
            && prefs.can_retry()
            && self
                .active_backend(&prefs)
                .is_some_and(|backend| self.matches_backend(&prefs, backend));
        let approval_available = is_local
            && prefs.can_retry()
            && !prefs.transport_lost()
            && prefs.device_approval.available();
        let control = |label: &str, primary: bool, extra_disabled: bool, action: Action| {
            let shared = shared.clone();
            let cancel_start = starting && matches!(action, Action::Stop);
            let needs_devices = matches!(action, Action::Revoke(_) | Action::Rename(_, _));
            let disabled = !available
                || extra_disabled
                || (!cancel_start
                    && (busy
                        || starting
                        || self.needs_read
                        || !self.snapshot_verified
                        || (needs_devices && !self.devices_verified)));
            let icon = match &action {
                Action::Start | Action::PairTunnel | Action::PairDirect => {
                    Some(chrome::ActionIcon::Link)
                }
                Action::Stop => Some(chrome::ActionIcon::Unplug),
                _ => None,
            };
            let press = move |s: &mut S| {
                let Some(state) = access(s) else {
                    return;
                };
                let prefs = shared.borrow();
                let Some(backend) = state.active_backend(&prefs).cloned() else {
                    return;
                };
                let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref()) else {
                    return;
                };
                state.start(&prefs, &backend, wake, action.clone());
            };
            match (primary, icon) {
                (true, Some(icon)) => chrome::primary_action_icon(label, icon, disabled, press),
                (false, Some(icon)) => chrome::secondary_action_icon(label, icon, disabled, press),
                (true, None) => chrome::primary_action(label, disabled, press),
                (false, None) => chrome::secondary_action(label, disabled, press),
            }
        };
        let refresh_shared = shared.clone();
        let refresh = chrome::refresh_icon_button(
            t("remoteControl.refresh"),
            !(available || approval_available) || busy,
            move |s: &mut S| {
                if is_local && approval_access(s).is_some() {
                    let mut prefs = refresh_shared.borrow_mut();
                    prefs.device_approval.invalidate();
                    if let Some(wake) = &prefs.main_wake {
                        wake();
                    }
                }
                let prefs = refresh_shared.borrow();
                let Some(state) = access(s).filter(|_| host_ready) else {
                    return;
                };
                let Some(backend) = state.active_backend(&prefs).cloned() else {
                    return;
                };
                let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref()) else {
                    return;
                };
                state.start(&prefs, &backend, wake, Action::Refresh { explicit: true });
            },
        )
        .key("remote-control-refresh");
        let mut rc = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::remote_header(
                t("remoteControl.title"),
                t("remoteControl.description"),
                chrome::server_scope_badge(t("settings.scope.server")),
                refresh,
            ));

        let mut devices_card = None;
        if let Some((status, devices)) = self.snapshot.as_ref().filter(|_| available) {
            let display_state = if (starting || self.start_pairing.is_some()) && !status.enabled {
                TunnelState::Connecting
            } else {
                status.state
            };
            let state_key = if status.disabled_by_administrator {
                "remoteControl.state.disabled"
            } else {
                display_state.i18n_key()
            };
            let disabled_info = status.disabled_by_administrator.then(|| {
                info_trigger::tip(
                    t("remoteControl.state.disabled"),
                    t("remoteControl.disabled.info"),
                    self.disabled_info_open,
                    move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.disabled_info_open = !state.disabled_info_open;
                        }
                    },
                )
                .key("remote-control-disabled-info")
            });
            let (subtitle, subtitle_is_url) = if !status.manageable {
                (t("remoteControl.status.hostOnly"), false)
            } else if let Some(url) = status.remote_url.as_deref() {
                (url, true)
            } else {
                (t("remoteControl.status.localOnly"), false)
            };
            let copy_url = subtitle_is_url.then(|| {
                let url = subtitle.to_owned();
                let copy_label = t(if self.copy.copied(subtitle) {
                    "remoteControl.pairing.copied"
                } else {
                    "remoteControl.pairing.copy"
                });
                let copy_shared = shared.clone();
                chrome::secondary_action_tx(copy_label, false, move |s: &mut S, tx| {
                    let Some(state) = access(s) else { return };
                    let prefs = copy_shared.borrow();
                    state.copy.write(&url, &prefs, tx);
                })
                .label(&format!("{copy_label} · {subtitle}"))
                .key("remote-control-copy-url")
            });
            let copy_error = subtitle_is_url
                .then(|| self.copy.failed(subtitle))
                .filter(|failed| *failed)
                .map(|_| {
                    rune_theme_codenomad::feedback::inline_error(t(
                        "messageSection.quote.copyFailed",
                    ))
                });
            let tone = if status.disabled_by_administrator {
                "stopped"
            } else if display_state == TunnelState::Connected {
                "connected"
            } else if display_state.is_connecting() {
                "connecting"
            } else if display_state == TunnelState::Error {
                "error"
            } else {
                "stopped"
            };
            rc = rc.child(chrome::remote_status_card(
                tone,
                t(state_key),
                disabled_info,
                subtitle,
                subtitle_is_url,
                copy_url,
                copy_error,
            ));
            if let Some(err) = status.error.as_deref().filter(|err| {
                display_state == TunnelState::Error
                    && self
                        .error
                        .as_ref()
                        .is_none_or(|shown| shown.as_str() != *err)
            }) {
                rc = rc.child(rune_theme_codenomad::feedback::inline_error(err));
            }

            if status.manageable && !status.disabled_by_administrator {
                let can_manage_tunnel = is_local && status.can_manage_tunnel();
                let mut actions = layout::action_row();
                let mut has_action = false;
                if status.enabled || starting {
                    actions = actions.child(
                        control(
                            t("remoteControl.newLink"),
                            true,
                            status.state != TunnelState::Connected || status.remote_url.is_none(),
                            Action::PairTunnel,
                        )
                        .key("remote-control-new-link"),
                    );
                    has_action = true;
                } else if can_manage_tunnel {
                    actions = actions.child(
                        control(t("remoteControl.start"), true, false, Action::Start)
                            .key("remote-control-start"),
                    );
                    has_action = true;
                }
                if can_manage_tunnel && (starting || can_stop(status)) {
                    actions = actions.child(
                        control(t("remoteControl.stop"), false, false, Action::Stop)
                            .key("remote-control-stop"),
                    );
                    has_action = true;
                }
                if has_action {
                    rc = rc.child(actions);
                }

                let mut origins: Vec<_> =
                    status.direct_origins.iter().map(String::as_str).collect();
                if is_local && let Some(recommended) = self.direct.recommended_origin() {
                    origins.sort_by_key(|origin| *origin != recommended);
                }
                if let Some(origin) = self.selected_direct_origin(status) {
                    let disabled = busy || starting || self.needs_read || !self.snapshot_verified;
                    let origin_label = t("remoteControl.direct.origin");
                    let picker = chrome::wide_stepping_picker(
                        "remote-direct-origin",
                        origin_label,
                        &origins,
                    )
                    .current(Some(origin))
                    .disabled(disabled)
                    .open(self.direct_origin_open && !disabled)
                    .on_toggle(move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.direct_origin_open = !state.direct_origin_open;
                        }
                    })
                    .on_close(move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.direct_origin_open = false;
                        }
                    })
                    .on_choose(move |s: &mut S, chosen, _| {
                        if let Some(state) = access(s)
                            && state.flight.is_none()
                            && state.starting.is_none()
                            && state.snapshot_verified
                            && state.snapshot.as_ref().is_some_and(|(status, _)| {
                                status.direct_origins.iter().any(|origin| origin == chosen)
                            })
                        {
                            state.direct_origin = Some(chosen.to_owned());
                            state.direct_origin_open = false;
                        }
                    });
                    let link_label = t("remoteControl.direct.newLink");
                    rc = rc.child(chrome::remote_direct_pairing_row(
                        t("remoteControl.direct.title"),
                        chrome::build_stacked_picker(picker, layers),
                        control(link_label, true, false, Action::PairDirect)
                            .label(&format!("{link_label} · {origin}"))
                            .key("remote-direct-new-link"),
                    ));
                }

                let previews_next = !status.previews;
                let previews_shared = shared.clone();
                let previews_info = info_trigger::tip(
                    t("remoteControl.previews.title"),
                    t("remoteControl.previews.info"),
                    self.previews_info_open,
                    move |s: &mut S| {
                        if let Some(state) = access(s) {
                            state.previews_info_open = !state.previews_info_open;
                        }
                    },
                )
                .key("remote-control-previews-info");
                let previews_switch = rune_theme_codenomad::selection_controls::Switch::new(
                    t("remoteControl.previews.title"),
                    status.previews,
                )
                .disabled(
                    !available || busy || starting || self.needs_read || !self.snapshot_verified,
                )
                .on_toggle(move |s: &mut S| {
                    let Some(state) = access(s) else { return };
                    let prefs = previews_shared.borrow();
                    if let Some(backend) = state.active_backend(&prefs).cloned()
                        && let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref())
                    {
                        state.start(&prefs, &backend, wake, Action::SetPreviews(previews_next));
                    }
                })
                .build()
                .key("remote-control-previews-switch");
                rc = rc.child(chrome::setting_row_with_info(
                    t("remoteControl.previews.title"),
                    Some(previews_info),
                    previews_switch,
                ));
            }

            if status.manageable
                && let Some(devices) = devices
            {
                let mut list =
                    col()
                        .full_width()
                        .separate(Space::Sm)
                        .child(chrome::heading_with_icon(
                            "shield-check",
                            t("remoteControl.devices.title"),
                        ));
                if is_local && !prefs.device_approval.is_saved_server() {
                    list =
                        list.children(approval::inline_view(self, shared, approval_access, edit));
                }
                if devices.is_empty() {
                    list = list.child(rune_theme_codenomad::feedback::empty_box(t(
                        "remoteControl.devices.empty",
                    )));
                }
                for device in devices {
                    let origin = device.origin.as_ref().map_or_else(
                        || t("remoteControl.devices.tunnel").to_owned(),
                        |origin| t("remoteControl.devices.direct").replace("{origin}", origin),
                    );
                    let origin = if let Some(name) = &device.invitation_name {
                        let invitation =
                            t("remoteControl.devices.viaInvitation").replace("{name}", name);
                        format!("{origin} · {invitation}")
                    } else {
                        origin
                    };
                    let uncertain = device.revocation_pending
                        || (self.needs_read
                            && matches!(&self.unconfirmed, Some(Mutation::Revoke(id, _)) if *id == device.id));
                    let detail = if uncertain {
                        t("remoteControl.devices.revocationPending").to_owned()
                    } else {
                        t("remoteControl.devices.lastSeen")
                            .replace("{time}", &pairing_view::last_seen(&device.last_seen_at))
                    };
                    let approved = device
                        .approved_by
                        .as_ref()
                        .map(|name| approval::approved_by(name));
                    let can_edit_device = available
                        && !busy
                        && !starting
                        && !self.needs_read
                        && self.snapshot_verified
                        && self.devices_verified
                        && !uncertain;
                    let actions = device_actions::view(
                        self,
                        device,
                        &origin,
                        &detail,
                        can_edit_device,
                        shared,
                        access,
                        edit,
                        &control,
                    );
                    list = list.child(chrome::remote_device_card(
                        &device.name,
                        &origin,
                        approved.as_deref(),
                        &detail,
                        uncertain,
                        actions,
                    ));
                }
                devices_card = Some(chrome::card(list));
            }
        }
        if available {
            if let Some(err) = &self.error {
                rc = rc.child(rune_theme_codenomad::feedback::inline_error(err.as_str()));
            }
        } else if host_ready
            && (!prefs.can_retry()
                || prefs.transport_lost()
                || if is_local {
                    prefs.backend.as_ref()
                } else {
                    self.server.backend()
                }
                .is_some_and(|b| !ServerOwner::backend_verified(b)))
        {
            rc = rc.child(rune_theme_codenomad::feedback::inline_error(t(
                "rune.connect_error",
            )));
        }

        let has_devices_card = devices_card.is_some();
        // REMOTE_CONTROL.md: Remote Control comes first; Direct/LAN access sits below in one
        // collapsed disclosure that opens automatically while the server listens beyond localhost.
        col()
            .full_width()
            .separate(Space::Md)
            .child(chrome::card(rc))
            .children(self.pairing.as_ref().filter(|_| available).map(|active| {
                chrome::card(pairing_view::view(
                    &active.pairing,
                    &self.copy,
                    busy,
                    shared,
                    access,
                ))
            }))
            .children(devices_card)
            .children(
                (is_local && (!has_devices_card || prefs.device_approval.is_saved_server()))
                    .then(|| approval::view(self, shared, approval_access, edit))
                    .flatten(),
            )
            .children(
                (is_local && available).then(|| self.direct.view(shared, available, access, edit)),
            )
    }

    /// Settings -> Chat: the Telegram, Discord and Slack cards of the selected server, or the
    /// state that stands in for them. Every connected client manages them.
    pub(in crate::settings) fn bridges_view<S: 'static>(
        &self,
        shared: &Rc<RefCell<Preferences>>,
        servers_support: ServersSupport,
        layers: &mut Vec<El>,
        access: fn(&mut S) -> Option<&mut Self>,
        edit: fn(&mut S) -> &mut Self,
    ) -> El {
        let prefs = shared.borrow();
        // Both settings shells already show the sign-in banner above the page.
        if prefs.can_reopen_home_auth() {
            return col();
        }
        let page = col()
            .full_width()
            .separate(Space::Md)
            .children(
                self.server
                    .selector_view(&prefs, servers_support, shared, layers, edit),
            );
        if !self.server.is_local() && !self.server.ready() {
            return page.child(self.server.status_card_view(&prefs, edit));
        }
        if self.shown_backend(&prefs).is_none() {
            let shared = shared.clone();
            return page.child(
                layout::action_row()
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "rune.connect_error",
                    )))
                    .child(layout::button(
                        t("sessionList.loadError.retry"),
                        !prefs.can_retry(),
                        move |_: &mut S| shared.borrow_mut().retry_general(),
                    )),
            );
        }
        // A server being rechecked keeps its cards, with their actions disabled.
        let verified = self.active_backend(&prefs).is_some();
        let cards = [
            self.telegram.view(shared, verified, layers, access, edit),
            self.discord.view(shared, verified, layers, access, edit),
            self.slack.view(shared, verified, layers, access, edit),
        ];
        if cards.iter().any(Option::is_some) {
            page.children(cards.into_iter().flatten().map(chrome::card))
        } else if self.telegram.hidden_unavailable
            && self.discord.hidden_unavailable
            && self.slack.hidden_unavailable
        {
            page.child(rune_theme_codenomad::feedback::empty_box(t(
                "settings.chat.bridgesUnavailable",
            )))
        } else {
            page.child(rune_theme_codenomad::loading::status(t("rune.loading")))
        }
    }
}
