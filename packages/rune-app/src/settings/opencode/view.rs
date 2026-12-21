use super::{ConfirmKind, ConfirmState, Preferences, ServiceAction, SetupExtras, Status, install};
use crate::strings::t;
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
    settings as chrome,
    window_frame::{InlineConfirm, InlineConfirmHeading},
};
use std::rc::Rc;

pub(in crate::settings) fn view<S: 'static>(
    status: &Status,
    prefs: &Preferences,
    start: impl Fn(&mut S) + 'static,
    check: impl Fn(&mut S) + 'static,
    status_mut: impl Fn(&mut S) -> &mut Status + 'static,
) -> El {
    let status_mut = Rc::new(status_mut);
    let start = Rc::new(start);
    let active_backend = status.active_backend(prefs);
    let target_online = active_backend.is_some() && !prefs.is_transport_lost();
    let install = status.active_install(prefs);
    let action_pending = install.busy() || status.service_flight.is_some();
    let checking = status.flight.is_some();
    let pending = action_pending || checking;
    let extras = status.extras.as_ref();
    let header_status = status.value.as_ref().map(|snapshot| {
        let label = if status.failed {
            "disconnected"
        } else {
            snapshot.state
        };
        t(&format!("settings.opencode.setup.{label}"))
    });
    let mut card = col()
        .full_width()
        .separate(Space::Sm)
        .child(chrome::card_header(
            t("settings.opencode.update.title"),
            None,
        ))
        .children(header_status.map(chrome::setting_status_title));
    if status.failed {
        card = card.child(rune_theme_codenomad::feedback::inline_error(t(
            "settings.opencode.setup.serviceError",
        )));
    }
    if let Some(error) = install.error(active_backend) {
        card = card.child(rune_theme_codenomad::feedback::inline_error(t(error)));
    } else if status.action_error {
        card = card.child(rune_theme_codenomad::feedback::inline_error(t(
            "settings.opencode.setup.actionFailed",
        )));
    }
    let mut primary_actions = Vec::new();
    if let Some(snapshot) = &status.value {
        let mut versions = vec![version(
            "settings.opencode.update.installed",
            snapshot.current.as_deref(),
        )];
        if snapshot.running.is_none() || snapshot.running != snapshot.current {
            versions.push(version(
                "settings.opencode.setup.daemon",
                snapshot.running.as_deref(),
            ));
        }
        card = card.child(chrome::divided_rows(versions));
        if !status.failed
            && snapshot.update_available
            && let Some(latest) = &snapshot.latest
        {
            card = card.child(
                text(rune_theme_codenomad::catalogue::format(
                    crate::strings::locale(),
                    "settings.opencode.update.available",
                    &[("version", latest)],
                ))
                .text_role(TextRole::Small)
                .role("status"),
            );
        }
        if !status.failed {
            if let Some(restart) = snapshot.restart {
                card = card.child(
                    text(t(restart))
                        .text_role(TextRole::Small)
                        .full_width()
                        .wrap()
                        .role("status")
                        .key("opencode-restart-status"),
                );
            }
            if snapshot.check_failed {
                card = card.child(
                    text(t("settings.opencode.update.checkFailed"))
                        .text_role(TextRole::Small)
                        .full_width()
                        .wrap()
                        .role("status")
                        .key("opencode-check-failed"),
                );
            }
            if snapshot.foreign_installation
                && !snapshot.can_upgrade
                && let Some((key, path)) = extras.and_then(|e| e.install_block.as_ref())
            {
                card = card.child(rune_theme_codenomad::feedback::inline_error(
                    rune_theme_codenomad::catalogue::format(
                        crate::strings::locale(),
                        key,
                        &[("path", path.as_str())],
                    ),
                ));
            } else if extras.is_some_and(|e| e.needs_manual(snapshot)) {
                card = card.child(
                    text(t("settings.opencode.setup.manual"))
                        .text_role(TextRole::Small)
                        .full_width()
                        .wrap(),
                );
            }
        }
        if !status.failed && install::Install::offered(snapshot) {
            let label = if let Some(legacy) = &snapshot.legacy_replacement {
                rune_theme_codenomad::catalogue::format(
                    crate::strings::locale(),
                    "settings.opencode.setup.legacy.action",
                    &[("version", legacy.version.as_str())],
                )
            } else if snapshot.foreign_installation {
                t("settings.opencode.setup.foreign.install").into()
            } else if snapshot.needs_shared_installation {
                t("settings.opencode.setup.sharedInstall").into()
            } else if snapshot.state == "missing" {
                t("settings.opencode.setup.install").into()
            } else {
                rune_theme_codenomad::catalogue::format(
                    crate::strings::locale(),
                    "settings.opencode.update.action",
                    &[("version", snapshot.latest.as_deref().unwrap_or(""))],
                )
            };
            let disabled = pending || !target_online;
            if let Some(legacy) = snapshot.legacy_replacement.clone() {
                let open_legacy_confirm = status_mut.clone();
                let expected_authority = status.authority.clone();
                let expected_binary = status.expected_binary(prefs);
                primary_actions.push(
                    chrome::primary_action(&label, disabled, move |s: &mut S| {
                        open_legacy_confirm(s).confirm = Some(ConfirmState {
                            kind: ConfirmKind::LegacyReplacement(legacy.clone()),
                            expected_authority: expected_authority.clone(),
                            expected_binary: expected_binary.clone(),
                        });
                    })
                    .key("opencode-install"),
                );
            } else {
                let start_install = start.clone();
                primary_actions.push(
                    chrome::primary_action(&label, disabled, move |s: &mut S| start_install(s))
                        .key("opencode-install"),
                );
            }
        }
        if !status.failed && extras.is_some_and(SetupExtras::can_connect) {
            let access = status_mut.clone();
            let on_connect = move |s: &mut S| {
                access(s).queued_action = Some(ServiceAction::Connect);
            };
            let button = if primary_actions.is_empty() {
                chrome::primary_action(
                    t("settings.opencode.setup.connect"),
                    pending || !target_online,
                    on_connect,
                )
            } else {
                chrome::secondary_action(
                    t("settings.opencode.setup.connect"),
                    pending || !target_online,
                    on_connect,
                )
            };
            primary_actions.push(button.key("opencode-connect"));
        }
        if !status.failed && extras.is_some_and(SetupExtras::prominent_restart) {
            let access = status_mut.clone();
            primary_actions.push(
                chrome::primary_action(
                    t("settings.opencode.setup.restart"),
                    action_pending || !target_online,
                    move |s: &mut S| {
                        access(s).queued_action = Some(ServiceAction::Restart);
                    },
                )
                .key("opencode-restart"),
            );
        }
    }
    if let Some(flight) = &status.service_flight {
        card = card.child(
            text(t(flight.action.progress_key()))
                .text_role(TextRole::Small)
                .role("status"),
        );
    } else if let Some(progress) = install.label() {
        card = card.child(text(t(progress)).text_role(TextRole::Small).role("status"));
    } else if checking {
        card = card.child(
            text(t("settings.opencode.update.checking"))
                .text_role(TextRole::Small)
                .role("status"),
        );
    } else if let Some(feedback) = status.feedback {
        card = card.child(
            text(t(feedback.key()))
                .text_role(TextRole::Small)
                .role("status"),
        );
    }
    if !primary_actions.is_empty() {
        card = card.child(
            layout::action_row()
                .key("opencode-primary-actions")
                .children(primary_actions),
        );
    }
    if let Some(ConfirmState {
        kind: ConfirmKind::LegacyReplacement(legacy),
        ..
    }) = &status.confirm
    {
        let loc = crate::strings::locale();
        let title = rune_theme_codenomad::catalogue::format(
            loc,
            "settings.opencode.setup.legacy.title",
            &[("version", legacy.version.as_str())],
        );
        let desc = rune_theme_codenomad::catalogue::format(
            loc,
            "settings.opencode.setup.legacy.confirm",
            &[
                ("version", legacy.version.as_str()),
                ("path", legacy.path.as_str()),
            ],
        );
        let action_label = rune_theme_codenomad::catalogue::format(
            loc,
            "settings.opencode.setup.legacy.action",
            &[("version", legacy.version.as_str())],
        );
        let expected_legacy = legacy.clone();
        let accept = status_mut.clone();
        let start_install = start.clone();
        let cancel = status_mut.clone();
        card = card.child(
            InlineConfirm::new("opencode-legacy-confirm", title)
                .message(desc)
                .focus_return("opencode-install")
                .cancel(t("alertDialog.actions.cancel"), move |s: &mut S| {
                    cancel(s).confirm = None;
                })
                .cancel_key("opencode-legacy-confirm-cancel")
                .confirm_primary(&action_label, move |s: &mut S| {
                    let st = accept(s);
                    let still_matches = st.confirm.as_ref().is_some_and(|c| {
                        c.kind == ConfirmKind::LegacyReplacement(expected_legacy.clone())
                    }) && st
                        .value
                        .as_ref()
                        .is_some_and(|v| v.legacy_replacement.as_ref() == Some(&expected_legacy));
                    st.confirm = None;
                    if still_matches {
                        start_install(s);
                    }
                })
                .confirm_key("opencode-legacy-confirm-proceed")
                .confirm_disabled(pending || !target_online)
                .build(),
        );
    }
    card = card.child(
        layout::action_row().key("opencode-check-actions").child(
            chrome::secondary_action(
                t("settings.opencode.setup.check"),
                pending || !target_online,
                check,
            )
            .key("opencode-check"),
        ),
    );
    if let Some(snapshot) = &status.value {
        let mut detail_rows = vec![version(
            "settings.opencode.setup.minimum",
            snapshot.minimum.as_deref(),
        )];
        if snapshot.recommended != snapshot.minimum {
            detail_rows.push(version(
                "settings.opencode.setup.recommended",
                snapshot.recommended.as_deref(),
            ));
        }
        let mut details = col()
            .full_width()
            .separate(Space::Sm)
            .child(chrome::divided_rows(detail_rows));
        if let Some(alert_key) = extras.and_then(SetupExtras::incompatibility_alert_key) {
            details = details.child(rune_theme_codenomad::feedback::inline_error(t(alert_key)));
        }
        let toggle_details = status_mut.clone();
        card = card.child(
            chrome::disclosure(
                t("settings.opencode.setup.diagnostics"),
                status.details_open,
                details,
                move |s: &mut S| {
                    let status = toggle_details(s);
                    status.details_open = !status.details_open;
                },
            )
            .key("opencode-diagnostics"),
        );

        let expected_authority = status.authority.clone();
        let expected_binary = status.expected_binary(prefs);
        let can_restart = !status.failed
            && !action_pending
            && target_online
            && extras.is_some_and(|e| e.can_restart);
        let can_reload = extras.is_some_and(|e| e.can_reload);
        let reload_enabled = !status.failed && !pending && target_online && can_reload;

        let mut troubleshooting_body = col().full_width().separate(Space::Sm);
        let open_restart_confirm = status_mut.clone();
        let restart_authority = expected_authority.clone();
        let restart_binary = expected_binary.clone();
        let mut troubleshooting_actions = layout::action_row().child(
            chrome::secondary_action(
                t("settings.opencode.setup.restartTroubleshooting"),
                !can_restart,
                move |s: &mut S| {
                    open_restart_confirm(s).confirm = Some(ConfirmState {
                        kind: ConfirmKind::RestartTroubleshooting,
                        expected_authority: restart_authority.clone(),
                        expected_binary: restart_binary.clone(),
                    });
                },
            )
            .key("opencode-troubleshooting-restart"),
        );
        if can_reload {
            let open_reload_confirm = status_mut.clone();
            let reload_authority = expected_authority;
            let reload_binary = expected_binary;
            troubleshooting_actions = troubleshooting_actions.child(
                chrome::secondary_action(
                    t("settings.opencode.setup.reload"),
                    !reload_enabled,
                    move |s: &mut S| {
                        open_reload_confirm(s).confirm = Some(ConfirmState {
                            kind: ConfirmKind::ReloadConfig,
                            expected_authority: reload_authority.clone(),
                            expected_binary: reload_binary.clone(),
                        });
                    },
                )
                .key("opencode-troubleshooting-reload"),
            );
        }
        troubleshooting_body = troubleshooting_body.child(troubleshooting_actions);

        if let Some(confirm) = &status.confirm
            && let Some((desc_key, confirm_label_key, trigger_key, action)) = match confirm.kind {
                ConfirmKind::RestartTroubleshooting => Some((
                    "settings.opencode.setup.restartDescription",
                    "settings.opencode.setup.restartTroubleshooting",
                    "opencode-troubleshooting-restart",
                    ServiceAction::Restart,
                )),
                ConfirmKind::ReloadConfig => Some((
                    "settings.opencode.setup.reloadDescription",
                    "settings.opencode.setup.reload",
                    "opencode-troubleshooting-reload",
                    ServiceAction::Reload,
                )),
                ConfirmKind::LegacyReplacement(_) => None,
            }
        {
            let accept = status_mut.clone();
            let cancel = status_mut.clone();
            let desc = t(desc_key);
            troubleshooting_body = troubleshooting_body.child(
                InlineConfirm::new("opencode-troubleshooting-confirm", t(confirm_label_key))
                    .heading(InlineConfirmHeading::Hidden)
                    .message(desc)
                    .focus_return(trigger_key)
                    .cancel(t("alertDialog.actions.cancel"), move |s: &mut S| {
                        cancel(s).confirm = None;
                    })
                    .cancel_key("opencode-confirm-cancel")
                    .confirm_primary(t(confirm_label_key), move |s: &mut S| {
                        let st = accept(s);
                        st.confirm = None;
                        st.queued_action = Some(action);
                    })
                    .confirm_key("opencode-confirm-proceed")
                    .confirm_disabled(action_pending || !target_online)
                    .build(),
            );
        }

        let toggle_troubleshooting = status_mut;
        card = card.child(
            chrome::disclosure(
                t("settings.opencode.setup.troubleshooting"),
                status.troubleshooting_open,
                troubleshooting_body,
                move |s: &mut S| {
                    let status = toggle_troubleshooting(s);
                    status.troubleshooting_open = !status.troubleshooting_open;
                    if !status.troubleshooting_open
                        && matches!(
                            status.confirm.as_ref().map(|c| &c.kind),
                            Some(ConfirmKind::RestartTroubleshooting | ConfirmKind::ReloadConfig)
                        )
                    {
                        status.confirm = None;
                    }
                },
            )
            .key("opencode-troubleshooting"),
        );
    }
    chrome::card(card).key("opencode-setup-card")
}

fn version(label: &str, value: Option<&str>) -> El {
    chrome::info_row_plain(t(label), value.unwrap_or("—"), value.is_none())
}
