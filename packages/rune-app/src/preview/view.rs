//! Semantic Rune view for Web Preview and integrated SideCar surfaces (`0` style-policy violations).
use super::{
    ViewKind, active_session_id, close_active, conflict_for_active, focus_active_owner, go_back,
    go_forward, is_occluded, is_showing_for_active_session, measure_viewport, open_external,
    reload, submit_address, toggle_active_session, transfer_active_ownership,
};
use crate::{State, screen, strings::t};
use rune::El;
use rune_theme_codenomad::{layout, web_preview as theme};

pub(crate) fn header_toggle(s: &State, touch: bool) -> Option<El> {
    let session = active_session_id(s)?;
    let active = is_showing_for_active_session(s) && s.preview.active_sidecar.is_none();
    let label = if active {
        t("sessionPreview.chat.button").to_owned()
    } else {
        elsewhere_title(s, &session).unwrap_or_else(|| t("sessionPreview.open.button").to_owned())
    };
    Some(theme::header_toggle(
        &label,
        active,
        false,
        touch,
        screen::action_tx(&s.input_scope, toggle_active_session),
    ))
}

/// Names the computer that shows the conversation's preview.
fn elsewhere_title(s: &State, session: &str) -> Option<String> {
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if let Some(other) = super::elsewhere(s, session) {
        return Some(rune_theme_codenomad::catalogue::format(
            crate::strings::locale(),
            "sessionPreview.owner.computer",
            &[("computer", &other.computer)],
        ));
    }
    let _ = (s, session);
    None
}

/// Why the page is not there, with the way to its setting when Remote Access keeps previews off.
pub(super) fn failure(error: &str) -> El {
    let off = codenomad_client::previews::PreviewError::Off.i18n_key();
    if error != t(off) {
        return rune_theme_codenomad::feedback::error_banner("web-preview-error", error);
    }
    let settings = layout::button_tx(t("settings.nav.remote"), false, |s: &mut State, _| {
        crate::settings::open_project_remote(s);
    })
    .key("web-preview-open-remote-access");
    theme::status_card(error, None, vec![settings])
}

#[cfg(test)]
pub(crate) fn view(s: &State) -> El {
    view_with_toolbar(s, false)
}

pub(crate) fn view_with_toolbar(s: &State, compact: bool) -> El {
    let scope = s.input_scope.clone();
    use rune_theme_codenomad::window_control::{CloseKind, close_button};
    let close = close_button(
        CloseKind::Window,
        t("sessionPreview.close"),
        screen::action_tx(&scope, close_active),
    )
    .key("web-preview-close");
    if super::is_active_sidecar(s)
        && let Some(sidecar) = &s.preview.active_sidecar
    {
        let locked_base = sidecar.locked_base_label();
        let remote = sidecar.remote.is_some();
        let native = s.preview.is_native_active();
        let can_back = (native && sidecar.native_can_back) || sidecar.history.can_back();
        let can_forward = (native && sidecar.native_can_forward) || sidecar.history.can_forward();
        let edit_scope = scope.clone();
        let toolbar = theme::toolbar(
            &sidecar.sidecar.name,
            compact,
            false,
            Some(&locked_base),
            &sidecar.path_edit,
            t("sidecars.path"),
            "/",
            can_back,
            can_forward,
            false,
            t("sidecars.back"),
            t("sessionPreview.forward"),
            t("sidecars.refresh"),
            t("sidecars.go"),
            t("sessionList.status.clear"),
            screen::action_tx(&scope, go_back),
            screen::action_tx(&scope, go_forward),
            screen::action_tx(&scope, reload),
            move |s: &mut State| {
                if s.current_scope(&edit_scope)
                    && let Some(active) = &mut s.preview.active_sidecar
                {
                    &mut active.path_edit
                } else {
                    &mut s.rejected_edit
                }
            },
            screen::action_tx(&scope, submit_address),
            // A saved server's SideCar content address stays confined to the embedded view.
            (!remote).then(|| {
                theme::external_button(
                    t("remoteAccess.address.open"),
                    screen::action_tx(&scope, open_external),
                )
            }),
            close,
        );
        let error = sidecar
            .error
            .as_deref()
            .map(|err| rune_theme_codenomad::feedback::error_banner("web-preview-error", err));
        let shown_address = if remote {
            locked_base.as_str()
        } else {
            sidecar.current_url.as_str()
        };
        let content = if !native {
            let reason = s.preview.unavailable_key().map(t).unwrap_or(shown_address);
            let open = (!remote).then(|| {
                layout::button_tx(
                    t("remoteAccess.address.open"),
                    false,
                    screen::action_tx(&scope, open_external),
                )
                .key("web-preview-open-external-fallback")
            });
            theme::status_card(
                &sidecar.sidecar.name,
                Some(reason),
                open.into_iter().collect(),
            )
        } else if is_occluded(s) {
            theme::status_card(&sidecar.sidecar.name, Some(shown_address), Vec::new())
        } else {
            rune::el()
        };
        let measure_scope = scope;
        return theme::viewport_shell(
            toolbar,
            None,
            error,
            content,
            move |s: &mut State, rect, tx| {
                if s.current_scope(&measure_scope) {
                    measure_viewport(s, rect, tx);
                }
            },
        );
    }

    // Session Web Preview
    let measure_scope = scope.clone();
    let measure = move |s: &mut State, rect, tx: &mut rune::Tx| {
        if s.current_scope(&measure_scope) {
            measure_viewport(s, rect, tx);
        } else {
            tx.live_only();
        }
    };
    if let Some(owner) = conflict_for_active(s) {
        let rev = owner.revision;
        let mut actions = vec![
            layout::button_tx(
                t("sessionPreview.owner.go"),
                false,
                screen::action_tx(&scope, focus_active_owner),
            )
            .key("web-preview-owner-go"),
        ];
        if owner.window == super::MAIN_WINDOW_ID {
            actions.push(
                layout::button_tx(
                    t("sessionPreview.owner.transfer"),
                    false,
                    screen::action_tx(&scope, move |s, tx| {
                        transfer_active_ownership(s, rev, tx);
                    }),
                )
                .key("web-preview-owner-transfer"),
            );
        }
        return theme::viewport_shell(
            theme::dismiss_toolbar(t("sessionPreview.title"), close),
            None,
            None,
            theme::status_card(t("sessionPreview.owner.otherTab"), None, actions),
            measure,
        );
    }

    let Some(session_id) = active_session_id(s) else {
        return rune::el();
    };
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if let Some(other) = super::elsewhere(s, &session_id) {
        let title = elsewhere_title(s, &session_id).unwrap_or_default();
        let page = if other.title.is_empty() {
            &other.url
        } else {
            &other.title
        };
        let open = layout::button_tx(
            t("sessionPreview.owner.transfer"),
            false,
            screen::action_tx(&scope, super::session::open_here),
        )
        .key("web-preview-open-here");
        return theme::viewport_shell(
            theme::dismiss_toolbar(t("sessionPreview.title"), close),
            None,
            None,
            theme::status_card(&title, Some(page), vec![open]),
            measure,
        );
    }
    let Some(entry) = s.preview.sessions.get(&session_id) else {
        return rune::el();
    };
    let is_target = s.preview.is_target(ViewKind::WebPreview, &session_id);
    let native = is_target && s.preview.is_native_active();
    let can_back = entry.can_back(native);
    let can_forward = entry.can_forward(native);
    if is_target
        && !native
        && let Some(reason) = s.preview.unavailable_key()
    {
        let title = t("sessionPreview.title");
        let open = (!entry.restricted
            && codenomad_client::previews::is_allowed_url(&entry.target_url))
        .then(|| {
            layout::button_tx(
                t("remoteAccess.address.open"),
                false,
                screen::action_tx(&scope, open_external),
            )
            .key("web-preview-open-external-fallback")
        });
        return theme::viewport_shell(
            theme::dismiss_toolbar(title, close),
            None,
            None,
            theme::status_card(title, Some(t(reason)), open.into_iter().collect()),
            |_: &mut State, _, tx| tx.live_only(),
        );
    }
    let edit_scope = scope.clone();
    let edit_sid = session_id;
    #[cfg(any(
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    let controls = [
        super::viewport_picker::trigger(s, entry),
        Some(theme::comment_button(
            t("sessionPreview.comment.mode"),
            super::comment::enabled(s),
            !entry.can_navigate_resolved()
                || entry.loading
                || entry.error.is_some()
                || s.composer.shell_mode,
            screen::action_tx(&scope, super::comment::toggle),
        )),
    ]
    .into_iter()
    .flatten();
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    let controls = controls.chain(native.then(|| {
        theme::detach_button(
            t("sessionPreview.detach"),
            false,
            screen::action_tx(&scope, super::detached::detach_active),
        )
    }));
    #[cfg(not(any(
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    )))]
    let controls = std::iter::empty();
    let toolbar = theme::toolbar(
        t("sessionPreview.title"),
        compact,
        false,
        None,
        &entry.address,
        t("sessionPreview.open.label"),
        t("sessionPreview.open.placeholder"),
        can_back,
        can_forward,
        entry.loading,
        t("sidecars.back"),
        t("sessionPreview.forward"),
        t("sidecars.refresh"),
        t("sidecars.go"),
        t("sessionList.status.clear"),
        screen::action_tx(&scope, go_back),
        screen::action_tx(&scope, go_forward),
        screen::action_tx(&scope, reload),
        move |s: &mut State| {
            if s.current_scope(&edit_scope)
                && let Some(preview) = s.preview.sessions.get_mut(&edit_sid)
            {
                &mut preview.address
            } else {
                &mut s.rejected_edit
            }
        },
        screen::action_tx(&scope, submit_address),
        controls,
        close,
    );
    #[cfg(any(
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    ))]
    let strip = super::viewport_picker::strip(s, entry);
    #[cfg(not(any(
        target_arch = "wasm32",
        target_os = "windows",
        target_os = "macos",
        target_os = "linux"
    )))]
    let strip = None;
    let content = if let Some(error) = entry.error.as_deref() {
        failure(error)
    } else if entry.loading {
        theme::status_card(t("rune.loading"), Some(&entry.target_url), Vec::new())
    } else if !entry.can_navigate_resolved() {
        theme::status_card(
            t("sessionPreview.title"),
            Some(t("rune.connect_error")),
            Vec::new(),
        )
    } else if !native || is_occluded(s) {
        theme::status_card(
            t("sessionPreview.title"),
            Some(&entry.target_url),
            Vec::new(),
        )
    } else {
        rune::el()
    };
    theme::viewport_shell(toolbar, strip, None, content, measure)
}
