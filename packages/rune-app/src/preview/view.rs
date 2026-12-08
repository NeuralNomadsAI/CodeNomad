//! Semantic Rune view for Web Preview and integrated SideCar surfaces (`0` style-policy violations).
use super::{
    ViewKind, active_session_id, close_active, conflict_for_active, focus_active_owner, go_back,
    go_forward, is_occluded, is_showing_for_active_session, measure_viewport, open_external,
    reload, submit_address, toggle_active_session, transfer_active_ownership,
};
use crate::{
    State,
    components::{button_tx, window_close_button::close_button},
    screen,
    strings::t,
};
use rune::El;
use rune_theme_codenomad::{layout, web_preview as theme};

pub(crate) fn header_toggle(s: &State, touch: bool) -> Option<El> {
    active_session_id(s)?;
    let active = is_showing_for_active_session(s) && s.preview.active_sidecar.is_none();
    let label = t(if active {
        "sessionPreview.chat.button"
    } else {
        "sessionPreview.open.button"
    });
    Some(theme::header_toggle(
        label,
        active,
        false,
        touch,
        screen::action_tx(&s.input_scope, toggle_active_session),
    ))
}

#[cfg(test)]
pub(crate) fn view(s: &State) -> El {
    view_with_toolbar(s, false)
}

pub(crate) fn view_with_toolbar(s: &State, compact: bool) -> El {
    let scope = s.input_scope.clone();
    let dark = layout::dark();
    if super::pinned_preview(s) {
        let title = t("sessionPreview.title");
        let close = close_button(
            &s.preview.close_button,
            "web-preview-close",
            dark,
            Some(t("sessionPreview.close")),
            |s: &mut State| &mut s.preview.close_button,
            screen::action_tx(&scope, close_active),
        );
        return theme::viewport_shell(
            theme::dismiss_toolbar(title, close),
            None,
            theme::status_card(
                title,
                Some(t("sessionPreview.pinnedUnavailable")),
                Vec::new(),
            ),
            |_: &mut State, _, tx| tx.live_only(),
        );
    }

    if super::is_active_sidecar(s)
        && let Some(sidecar) = &s.preview.active_sidecar
    {
        let locked_base = sidecar.locked_base_label();
        let remote = sidecar.remote.is_some();
        let native = s.preview.is_native_active();
        let can_back = (native && sidecar.native_can_back) || sidecar.history.can_back();
        let can_forward = (native && sidecar.native_can_forward) || sidecar.history.can_forward();
        let close = close_button(
            &s.preview.close_button,
            "web-preview-close",
            dark,
            Some(t("sessionPreview.close")),
            |s: &mut State| &mut s.preview.close_button,
            screen::action_tx(&scope, close_active),
        );
        let edit_scope = scope.clone();
        let toolbar = theme::toolbar(
            &sidecar.sidecar.name,
            compact,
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
        let error = sidecar.error.as_deref().map(theme::error_banner);
        let shown_address = if remote {
            locked_base.as_str()
        } else {
            sidecar.current_url.as_str()
        };
        let content = if !native {
            let reason = s.preview.unavailable_key().map(t).unwrap_or(shown_address);
            let open = (!remote).then(|| {
                button_tx(
                    "web-preview-open-external-fallback",
                    t("remoteAccess.address.open"),
                    false,
                    screen::action_tx(&scope, open_external),
                )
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
        return theme::viewport_shell(toolbar, error, content, move |s: &mut State, rect, tx| {
            if s.current_scope(&measure_scope) {
                measure_viewport(s, rect, tx);
            }
        });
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
        let close = close_button(
            &s.preview.close_button,
            "web-preview-close",
            dark,
            Some(t("sessionPreview.close")),
            |s: &mut State| &mut s.preview.close_button,
            screen::action_tx(&scope, close_active),
        );
        let rev = owner.revision;
        let mut actions = vec![button_tx(
            "web-preview-owner-go",
            t("sessionPreview.owner.go"),
            false,
            screen::action_tx(&scope, focus_active_owner),
        )];
        if owner.window == super::MAIN_WINDOW_ID {
            actions.push(button_tx(
                "web-preview-owner-transfer",
                t("sessionPreview.owner.transfer"),
                false,
                screen::action_tx(&scope, move |s, tx| {
                    transfer_active_ownership(s, rev, tx);
                }),
            ));
        }
        return theme::viewport_shell(
            theme::dismiss_toolbar(t("sessionPreview.title"), close),
            None,
            theme::status_card(t("sessionPreview.owner.otherTab"), None, actions),
            measure,
        );
    }

    let Some(session_id) = active_session_id(s) else {
        return rune::el();
    };
    let Some(entry) = s.preview.sessions.get(&session_id) else {
        return rune::el();
    };
    let is_target = s.preview.is_target(ViewKind::WebPreview, &session_id);
    let native = is_target && s.preview.is_native_active();
    let can_back = entry.can_back(native);
    let can_forward = entry.can_forward(native);
    let close = close_button(
        &s.preview.close_button,
        "web-preview-close",
        dark,
        Some(t("sessionPreview.close")),
        |s: &mut State| &mut s.preview.close_button,
        screen::action_tx(&scope, close_active),
    );
    if is_target
        && !native
        && let Some(reason) = s.preview.unavailable_key()
    {
        let title = t("sessionPreview.title");
        return theme::viewport_shell(
            theme::dismiss_toolbar(title, close),
            None,
            theme::status_card(title, Some(t(reason)), Vec::new()),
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
        super::viewport_picker::view(s, entry, None),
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
    let content = if let Some(error) = entry.error.as_deref() {
        theme::error_banner(error)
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
    theme::viewport_shell(toolbar, None, content, measure)
}
