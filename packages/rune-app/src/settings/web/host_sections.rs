use super::super::{Preferences, ServerOwner, opencode, remote, responsive::Section};
use super::pairing_required;
use crate::{State, strings::t};
use rune::{El, col};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
};

fn remote_access(s: &mut State) -> Option<&mut remote::Remote> {
    if pairing_required(s) {
        return None;
    }
    let panel = &mut s.settings.web;
    (panel.shown && panel.section == Section::Remote).then_some(&mut panel.remote)
}

pub(super) fn bridges_access(s: &mut State) -> Option<&mut remote::Remote> {
    if pairing_required(s) {
        return None;
    }
    let panel = &mut s.settings.web;
    (panel.shown && panel.section == Section::Conversation).then_some(&mut panel.remote)
}

pub(super) fn opencode_view(s: &State, prefs: &Preferences, layers: &mut Vec<El>) -> El {
    let panel = &s.settings.web;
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
    let body = col().full_width().children(selector);
    let Some(owner) = panel.opencode.owner(&s.settings.shared) else {
        return body.child(opencode::remote_status_view(
            &panel.opencode,
            prefs,
            |s: &mut State| &mut s.settings.web.opencode,
        ));
    };
    let status = opencode::view(
        &panel.opencode,
        prefs,
        |s: &mut State| {
            let panel = &mut s.settings.web;
            let mut prefs = s.settings.shared.borrow_mut();
            if panel.shown && panel.section == Section::OpenCode {
                panel.opencode.start(&mut prefs, Some(s.wake.clone()));
            }
        },
        |s: &mut State| {
            let panel = &mut s.settings.web;
            let mut prefs = s.settings.shared.borrow_mut();
            if panel.shown && panel.section == Section::OpenCode {
                panel.opencode.read(&mut prefs, Some(&s.wake), Some(true));
            }
        },
        |s| &mut s.settings.web.opencode,
    );
    let logs_action = opencode::logs_action_view(
        &panel.opencode,
        prefs,
        &s.settings.shared,
        wake.clone(),
        layers,
        |s: &mut State| &mut s.settings.web.opencode,
    );
    body.child(status)
        .child(opencode::executable_view(
            &panel.opencode,
            &owner.borrow(),
            owner,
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
        .child(
            panel
                .logging
                .view(owner, layers, logs_action, |s: &mut State| {
                    &mut s.settings.web.logging
                }),
        )
}

pub(super) fn remote_view(s: &State, prefs: &Preferences, layers: &mut Vec<El>) -> El {
    let panel = &s.settings.web;
    col()
        .full_width()
        .separate(Space::Sm)
        .child(panel.remote.view_with_servers(
            &s.settings.shared,
            panel.servers_support(prefs),
            layers,
            remote_access,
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
            .child(rune_theme_codenomad::feedback::retry_row(
                t("rune.connect_error"),
                layout::button(
                    t("sessionList.loadError.retry"),
                    !prefs.can_retry(),
                    |s: &mut State| {
                        s.settings.shared.borrow_mut().retry_general();
                        s.settings.web.scope.retry();
                        (s.wake)();
                    },
                ),
            ))
            .children(panel.config_files.has_editor().then(|| {
                panel
                    .config_files
                    .view(layers, &s.settings.shared, |s: &mut State| {
                        &mut s.settings.web.config_files
                    })
            }))
    } else if panel.scope.config_files_failed(prefs) {
        rune_theme_codenomad::feedback::retry_row(
            t("rune.connect_error"),
            layout::button(t("sessionList.loadError.retry"), false, |s: &mut State| {
                s.settings.web.scope.retry();
                (s.wake)();
            }),
        )
    } else if panel.scope.config_files_unsupported(prefs) {
        rune_theme_codenomad::feedback::inline_error(t("settings.configFiles.errors.loadList"))
    } else {
        rune_theme_codenomad::loading::status(t("rune.loading"))
    }
}
