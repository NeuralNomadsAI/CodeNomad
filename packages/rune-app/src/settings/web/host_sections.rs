use super::super::{Preferences, ServerOwner, opencode, remote, responsive::Section};
use super::pairing_required;
use crate::{State, strings::t};
use rune::{El, col};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
};

fn approval_access(s: &mut State) -> Option<&mut remote::Remote> {
    if pairing_required(s) {
        return None;
    }
    let panel = &mut s.settings.web;
    (panel.shown && panel.section == Section::Remote).then_some(&mut panel.remote)
}

pub(super) fn opencode_view(
    s: &State,
    prefs: &Preferences,
    local: bool,
    opencode_ready: bool,
    layers: &mut Vec<El>,
) -> El {
    let panel = &s.settings.web;
    let transport_issue = prefs.transport_lost()
        || !prefs.can_retry()
        || prefs
            .backend
            .as_ref()
            .is_some_and(|b| !ServerOwner::backend_verified(b));
    let wake = Some(s.wake.clone());
    let servers_support = panel.servers_support(prefs);
    let selector = opencode::server_selector_view(
        &panel.opencode,
        prefs,
        servers_support,
        &s.settings.shared,
        layers,
        |s: &mut State| &mut s.settings.web.opencode,
    );
    let mut body = col()
        .full_width()
        .children(
            (!opencode_ready && (transport_issue || panel.scope.local_failed(prefs))).then(|| {
                layout::action_row()
                    .key("opencode-connect-error")
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "rune.connect_error",
                    )))
                    .child(layout::button(
                        t("sessionList.loadError.retry"),
                        !prefs.can_retry(),
                        |s: &mut State| {
                            s.settings.shared.borrow_mut().retry_general();
                            s.settings.web.scope.retry();
                            (s.wake)();
                        },
                    ))
            }),
        )
        .children(selector);
    if panel.opencode.is_local() || panel.opencode.remote_ready() {
        body = body.child(opencode::view(
            &panel.opencode,
            prefs,
            |s: &mut State| {
                let panel = &mut s.settings.web;
                let mut prefs = s.settings.shared.borrow_mut();
                if panel.shown && panel.section == Section::OpenCode && panel.opencode_ready(&prefs)
                {
                    panel.opencode.start(&mut prefs, Some(s.wake.clone()));
                }
            },
            |s: &mut State| {
                let panel = &mut s.settings.web;
                let mut prefs = s.settings.shared.borrow_mut();
                if panel.shown && panel.section == Section::OpenCode && panel.opencode_ready(&prefs)
                {
                    panel.opencode.read(&mut prefs, Some(&s.wake), Some(true));
                }
            },
            |s| &mut s.settings.web.opencode,
        ));
    } else {
        body = body.child(opencode::remote_status_view(
            &panel.opencode,
            prefs,
            |s: &mut State| &mut s.settings.web.opencode,
        ));
    }
    if opencode_ready && panel.opencode.is_local() {
        let logs_action = if local {
            opencode::logs_action_view(
                &panel.opencode,
                prefs,
                &s.settings.shared,
                wake.clone(),
                layers,
                |s: &mut State| &mut s.settings.web.opencode,
            )
        } else {
            rune::el()
        };
        body =
            body.child(opencode::executable_view(
                &panel.opencode,
                prefs,
                &s.settings.shared,
                wake.clone(),
                |s: &mut State| &mut s.settings.web.opencode,
            ))
            .child(opencode::login_start_view(
                &panel.opencode,
                prefs,
                &s.settings.shared,
                wake,
                |s: &mut State| &mut s.settings.web.opencode,
            ))
            .child(panel.logging.view(
                &s.settings.shared,
                layers,
                logs_action,
                |s: &mut State| &mut s.settings.web.logging,
            ));
    } else if opencode_ready && panel.opencode.remote_ready() {
        body = body.child(opencode::login_start_view(
            &panel.opencode,
            prefs,
            &s.settings.shared,
            wake,
            |s: &mut State| &mut s.settings.web.opencode,
        ));
    }
    body
}

pub(super) fn remote_view(
    s: &State,
    prefs: &Preferences,
    remote_ready: bool,
    layers: &mut Vec<El>,
) -> El {
    let panel = &s.settings.web;
    let transport_issue = prefs.transport_lost()
        || !prefs.can_retry()
        || prefs
            .backend
            .as_ref()
            .is_some_and(|b| !ServerOwner::backend_verified(b));
    col()
        .full_width()
        .separate(Space::Sm)
        .children(
            (!remote_ready && (transport_issue || panel.scope.local_failed(prefs))).then(|| {
                layout::action_row()
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "rune.connect_error",
                    )))
                    .child(layout::button(
                        t("sessionList.loadError.retry"),
                        !prefs.can_retry(),
                        |s: &mut State| {
                            s.settings.shared.borrow_mut().retry_general();
                            s.settings.web.scope.retry();
                            (s.wake)();
                        },
                    ))
            }),
        )
        .child(panel.remote.view_gated(
            &s.settings.shared,
            remote_ready,
            layers,
            |s: &mut State| {
                let paired = !pairing_required(s);
                let panel = &mut s.settings.web;
                (paired
                    && panel.shown
                    && panel.section == Section::Remote
                    && panel.remote_ready(&s.settings.shared.borrow()))
                .then_some(&mut panel.remote)
            },
            approval_access,
            |s: &mut State| &mut s.settings.web.remote,
        ))
}

pub(super) fn config_files_view(s: &State, prefs: &Preferences, layers: &mut Vec<El>) -> El {
    let panel = &s.settings.web;
    if panel.scope.config_files(prefs) {
        panel
            .config_files
            .view(layers, &s.settings.shared, |s: &mut State| {
                &mut s.settings.web.config_files
            })
    } else if prefs.transport_lost()
        || !prefs.can_retry()
        || prefs
            .backend
            .as_ref()
            .is_some_and(|b| !ServerOwner::backend_verified(b))
    {
        col()
            .full_width()
            .child(
                layout::action_row()
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "rune.connect_error",
                    )))
                    .child(layout::button(
                        t("sessionList.loadError.retry"),
                        !prefs.can_retry(),
                        |s: &mut State| {
                            s.settings.shared.borrow_mut().retry_general();
                            s.settings.web.scope.retry();
                            (s.wake)();
                        },
                    )),
            )
            .children(panel.config_files.has_editor().then(|| {
                panel
                    .config_files
                    .view(layers, &s.settings.shared, |s: &mut State| {
                        &mut s.settings.web.config_files
                    })
            }))
    } else if panel.scope.config_files_failed(prefs) {
        layout::action_row()
            .child(rune_theme_codenomad::feedback::inline_error(t(
                "rune.connect_error",
            )))
            .child(layout::button(
                t("sessionList.loadError.retry"),
                false,
                |s: &mut State| {
                    s.settings.web.scope.retry();
                    (s.wake)();
                },
            ))
    } else if panel.scope.config_files_unsupported(prefs) {
        rune_theme_codenomad::feedback::inline_error(t("settings.configFiles.errors.loadList"))
    } else {
        rune_theme_codenomad::loading::status(t("rune.loading"))
    }
}
