//! Semantic Rune view for Web Preview and integrated SideCar surfaces (`0` style-policy violations).
use super::{
    active_session_id, close_active, conflict_for_active, focus_active_owner, go_back, go_forward,
    is_occluded, is_showing_for_active_session, measure_viewport, open_external, reload,
    submit_address, toggle_active_session, transfer_active_ownership,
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
    let session_id = active_session_id(s)?;
    let _ = session_id;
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

pub(crate) fn view(s: &State) -> El {
    let scope = s.input_scope.clone();
    let dark = layout::dark();

    if let Some(sidecar) = &s.preview.active_sidecar {
        let locked_base = sidecar.locked_base_label();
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
            Some(&locked_base),
            &sidecar.path_edit,
            t("sidecars.path"),
            "/",
            can_back,
            can_forward,
            t("sidecars.back"),
            t("sessionPreview.forward"),
            t("sidecars.refresh"),
            t("sidecars.go"),
            t("remoteAccess.address.open"),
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
            screen::action_tx(&scope, open_external),
            close,
        );
        let error = sidecar.error.as_deref().map(theme::error_banner);
        let content = if !native {
            let reason = s
                .preview
                .unavailable_key()
                .map(t)
                .unwrap_or(sidecar.current_url.as_str());
            theme::status_card(
                &sidecar.sidecar.name,
                Some(reason),
                vec![button_tx(
                    "web-preview-open-external-fallback",
                    t("remoteAccess.address.open"),
                    false,
                    screen::action_tx(&scope, open_external),
                )],
            )
        } else if is_occluded(s) {
            theme::status_card(
                &sidecar.sidecar.name,
                Some(&sidecar.current_url),
                Vec::new(),
            )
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
        let empty_edit = rune::edit::TextEdit::new("");
        let toolbar = theme::toolbar(
            t("sessionPreview.title"),
            None,
            &empty_edit,
            t("sessionPreview.open.label"),
            t("sessionPreview.open.placeholder"),
            false,
            false,
            t("sidecars.back"),
            t("sessionPreview.forward"),
            t("sidecars.refresh"),
            t("sidecars.go"),
            t("remoteAccess.address.open"),
            |_, _| {},
            |_, _| {},
            |_, _| {},
            |s: &mut State| &mut s.rejected_edit,
            |_, _| {},
            |_, _| {},
            close,
        );
        return theme::viewport_shell(
            toolbar,
            None,
            theme::status_card(t("sessionPreview.owner.otherTab"), None, actions),
            |_: &mut State, _, tx| tx.live_only(),
        );
    }

    let Some(session_id) = active_session_id(s) else {
        return rune::el();
    };
    let Some(entry) = s.preview.sessions.get(&session_id) else {
        return rune::el();
    };
    let native = s.preview.is_native_active();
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
    let edit_scope = scope.clone();
    let edit_sid = session_id.clone();
    let toolbar = theme::toolbar(
        t("sessionPreview.title"),
        None,
        &entry.address,
        t("sessionPreview.open.label"),
        t("sessionPreview.open.placeholder"),
        can_back,
        can_forward,
        t("sidecars.back"),
        t("sessionPreview.forward"),
        t("sidecars.refresh"),
        t("sidecars.go"),
        t("remoteAccess.address.open"),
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
        screen::action_tx(&scope, open_external),
        close,
    );
    let error = entry.error.as_deref().map(theme::error_banner);
    let content = if entry.loading {
        theme::status_card(t("rune.loading"), Some(&entry.target_url), Vec::new())
    } else if !entry.can_navigate_resolved() {
        let detail = entry
            .error
            .as_deref()
            .unwrap_or_else(|| t("rune.connect_error"));
        theme::status_card(
            t("sessionPreview.title"),
            Some(detail),
            vec![button_tx(
                "web-preview-open-external-fallback",
                t("remoteAccess.address.open"),
                false,
                screen::action_tx(&scope, open_external),
            )],
        )
    } else if !native {
        let detail = s
            .preview
            .unavailable_key()
            .map(t)
            .unwrap_or(entry.target_url.as_str());
        theme::status_card(
            t("sessionPreview.title"),
            Some(detail),
            vec![button_tx(
                "web-preview-open-external-fallback",
                t("remoteAccess.address.open"),
                false,
                screen::action_tx(&scope, open_external),
            )],
        )
    } else if is_occluded(s) {
        theme::status_card(
            t("sessionPreview.title"),
            Some(&entry.target_url),
            Vec::new(),
        )
    } else {
        rune::el()
    };
    let measure_scope = scope;
    theme::viewport_shell(toolbar, error, content, move |s: &mut State, rect, tx| {
        if s.current_scope(&measure_scope) {
            measure_viewport(s, rect, tx);
        }
    })
}
