//! Unified inline SideCars catalog and Create/Edit/Delete form rendered inside the Home Browse
//! card for both the local host and browsed remote servers.
use crate::{
    State,
    backend::Backend,
    components::button_tx,
    launcher::{self, recent, sidecar_catalog},
    screen,
    strings::t,
    workspace,
};
use codenomad_client::sidecars::{PrefixMode, SideCar, SideCarStatus};
use rune::{El, Tx, col};
use rune_theme_codenomad::{
    Space, field_kit, info_trigger, launcher as theme,
    layout::{self, Layout},
    settings as chrome,
};

pub(super) const CATALOG_ROW_KEY: &str = "launcher-browse-sidecars";
pub(super) const BACK_BUTTON_KEY: &str = "sidecars-back";
pub(super) const ADD_BUTTON_KEY: &str = "sidecars-catalog-add";

pub(super) fn enter(s: &mut State, tx: &mut Tx) {
    let is_remote = {
        let Some(l) = s.screen.launcher_mut() else {
            return;
        };
        if !sidecar_catalog::supported(l) {
            return;
        }
        l.browse_sidecars = true;
        l.sidecar_catalog.reset();
        if l.saved_server.is_some() {
            launcher::remote_sidecars::refresh_now(l);
            true
        } else {
            false
        }
    };
    if !is_remote {
        crate::settings::refresh_local_sidecars(s);
    }
    tx.focus(BACK_BUTTON_KEY, true);
}

pub(super) fn back(s: &mut State, tx: &mut Tx) -> bool {
    let in_flight = sidecar_catalog::is_in_flight(s);
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if !l.browse_sidecars {
        return false;
    }
    if in_flight {
        return true;
    }
    if l.sidecar_catalog.close_form(false) {
        tx.focus(ADD_BUTTON_KEY, true);
        return true;
    }
    l.browse_sidecars = false;
    l.sidecar_catalog.reset();
    tx.focus(CATALOG_ROW_KEY, true);
    true
}

pub(super) fn open_or_focus(s: &mut State, sidecar: SideCar, tx: &mut Tx) {
    if !sidecar.status.is_running() {
        return;
    }
    if let Some(tab_key) = workspace::open_tab_for_host_sidecar(s, &sidecar.id) {
        launcher::remember_sidecar_recent(s, &sidecar.id, recent::now_epoch_ms());
        workspace::select(s, &tab_key, tx);
    } else {
        workspace::open_sidecar_in_tab(s, sidecar, None, tx);
    }
}

fn open_or_focus_remote(s: &mut State, sidecar: SideCar, backend: Backend, tx: &mut Tx) {
    if !sidecar.status.is_running() {
        return;
    }
    if let Some(tab_key) = workspace::open_tab_for_remote_sidecar(s, &backend, &sidecar.id) {
        workspace::select(s, &tab_key, tx);
    } else {
        workspace::open_remote_sidecar_in_tab(s, sidecar, backend, tx);
    }
}

fn inline_form(
    s: &State,
    form: &sidecar_catalog::FormState,
    disabled: bool,
    submit_disabled: bool,
) -> El {
    let scope = s.input_scope.clone();
    let form_escape = |scope: std::rc::Rc<()>| {
        move |s: &mut State, event: &rune::KeyEvent, tx: &mut Tx| {
            s.current_scope(&scope)
                && event.key == rune::Key::Escape
                && event.mods == rune::Mods::default()
                && !s
                    .screen
                    .launcher()
                    .is_some_and(|l| l.sidecar_catalog.is_composing())
                && back(s, tx)
        }
    };
    fn clear_form_error(s: &mut State, _: &mut Tx) {
        if let Some(form) = s
            .screen
            .launcher_mut()
            .and_then(|l| l.sidecar_catalog.form.as_mut())
        {
            form.error = None;
        }
    }
    let name_field = layout::field(&form.name)
        .label(t("sidecars.form.name"))
        .disabled(disabled)
        .on_edit(screen::edit(&scope, screen::Editor::SideCarName))
        .on_change(screen::action_tx(&scope, clear_form_error))
        .on_submit(screen::action_tx(&scope, sidecar_catalog::submit))
        .on_key(form_escape(scope.clone()))
        .build(&field_kit(layout::dark()))
        .key("sidecars-form-name");
    let port_field = layout::hinted_literal_field(&form.port, "3000")
        .label(t("sidecars.form.port"))
        .disabled(disabled)
        .on_edit(screen::edit(&scope, screen::Editor::SideCarPort))
        .on_change(screen::action_tx(&scope, clear_form_error))
        .on_submit(screen::action_tx(&scope, sidecar_catalog::submit))
        .on_key(form_escape(scope.clone()))
        .build(&field_kit(layout::dark()))
        .key("sidecars-form-port");

    let protocol_options = [
        t("sidecars.form.protocol.https"),
        t("sidecars.form.protocol.http"),
    ];
    let protocol_scope = scope.clone();
    let protocol_control = chrome::segments(
        t("sidecars.form.protocol"),
        &protocol_options,
        Some(usize::from(form.insecure)),
        disabled,
        move |s: &mut State, idx| {
            if s.current_scope(&protocol_scope)
                && let Some(form) = s
                    .screen
                    .launcher_mut()
                    .and_then(|l| l.sidecar_catalog.form.as_mut())
            {
                form.insecure = idx == 1;
                form.error = None;
            }
        },
    )
    .key("sidecars-form-protocol");

    let prefix_options = [
        t("sidecars.form.prefixMode.strip"),
        t("sidecars.form.prefixMode.preserve"),
    ];
    let prefix_info = info_trigger::tip(
        t("sidecars.form.prefixMode"),
        t("sidecars.form.prefixMode.help"),
        form.prefix_help_open,
        screen::action(&scope, |s| {
            if let Some(form) = s
                .screen
                .launcher_mut()
                .and_then(|l| l.sidecar_catalog.form.as_mut())
            {
                form.prefix_help_open = !form.prefix_help_open;
            }
        }),
    )
    .key("sidecars-prefix-help");
    let prefix_scope = scope.clone();
    let prefix_control = chrome::segments(
        t("sidecars.form.prefixMode"),
        &prefix_options,
        Some(usize::from(form.prefix_mode == PrefixMode::Preserve)),
        disabled,
        move |s: &mut State, idx| {
            if s.current_scope(&prefix_scope)
                && let Some(form) = s
                    .screen
                    .launcher_mut()
                    .and_then(|l| l.sidecar_catalog.form.as_mut())
            {
                form.prefix_mode = if idx == 1 {
                    PrefixMode::Preserve
                } else {
                    PrefixMode::Strip
                };
                form.error = None;
            }
        },
    )
    .key("sidecars-form-prefix-mode");

    let submit_label = if form.editing_id.is_some() {
        t("folderSelection.servers.dialog.save")
    } else {
        t("sidecars.form.add")
    };
    let actions = layout::action_row()
        .key("sidecars-form-actions")
        .separate(Space::Sm)
        .child(
            chrome::primary_action_tx(
                submit_label,
                disabled || submit_disabled,
                screen::action_tx(&scope, sidecar_catalog::submit),
            )
            .key("sidecars-form-submit"),
        )
        .child(button_tx(
            "sidecars-form-cancel",
            t("folderSelection.servers.dialog.cancel"),
            disabled,
            screen::action_tx(&scope, |s, tx| {
                let in_flight = sidecar_catalog::is_in_flight(s);
                if let Some(l) = s.screen.launcher_mut()
                    && l.sidecar_catalog.close_form(in_flight)
                {
                    tx.focus(ADD_BUTTON_KEY, true);
                }
            }),
        ));

    let name_port = theme::sidecar_name_port_row(
        theme::sidecar_form_field(t("sidecars.form.name"), None, name_field),
        theme::sidecar_form_field(t("sidecars.form.port"), None, port_field),
    );
    let options = theme::sidecar_options_row(
        theme::sidecar_form_field(t("sidecars.form.protocol"), None, protocol_control),
        theme::sidecar_form_field(
            t("sidecars.form.prefixMode"),
            Some(prefix_info),
            prefix_control,
        ),
    );
    let mut content = col()
        .key("sidecars-form-body")
        .full_width()
        .separate(Space::Sm)
        .child(name_port)
        .child(options);
    if let Some(error) = form.error.as_deref() {
        content = content
            .child(rune_theme_codenomad::feedback::inline_error(error).key("sidecars-form-error"));
    }
    theme::sidecar_form_panel(content.child(actions))
}

pub(super) fn view(
    s: &State,
    l: &launcher::Launcher,
    sidecars: &[SideCar],
    remote_backend: Option<&Backend>,
    disabled: bool,
) -> El {
    let scope = s.input_scope.clone();
    let in_flight = sidecar_catalog::is_in_flight(s);
    let mutation_blocked = sidecar_catalog::is_mutation_blocked(s);
    let controls_disabled = disabled || in_flight;
    let local_busy_id = if remote_backend.is_none() {
        crate::settings::local_sidecar_busy_id(s)
    } else {
        None
    };

    let mut body = col().full_width().child(theme::sidecars_navigation_header(
        BACK_BUTTON_KEY,
        t("remoteBrowse.back"),
        controls_disabled,
        screen::action_tx(&scope, |s, tx| {
            back(s, tx);
        }),
        t("settings.nav.sidecars"),
        ADD_BUTTON_KEY,
        t("folderSelection.newSidecar"),
        controls_disabled,
        screen::action_tx(&scope, |s, tx| {
            let in_flight = sidecar_catalog::is_in_flight(s);
            if let Some(l) = s.screen.launcher_mut()
                && l.sidecar_catalog.toggle_create(in_flight)
            {
                tx.focus("sidecars-form-name", true);
            }
        }),
    ));
    if let Some(form) = l.sidecar_catalog.form.as_ref() {
        body = body.child(inline_form(s, form, controls_disabled, mutation_blocked));
    }
    if let Some(error) = l.sidecar_catalog.action_error.as_deref() {
        body = body.child(theme::remote_error(error).key("sidecars-action-error"));
    }
    if sidecars.is_empty() {
        if l.sidecar_catalog.form.is_none() {
            body = body.child(
                rune_theme_codenomad::feedback::EmptyState::row(t("sidecars.settings.empty"))
                    .pad(Space::Lg)
                    .centered()
                    .build()
                    .key("sidecars-empty"),
            );
        }
        return body;
    }
    for sidecar in sidecars {
        let status_key = match sidecar.status {
            SideCarStatus::Running => "sidecars.status.running",
            SideCarStatus::Stopped => "sidecars.status.stopped",
        };
        let row_key = format!("launcher-sidecar-{}", sidecar.id);
        let row_busy = if remote_backend.is_some() {
            l.sidecar_catalog.busy_id.as_deref() == Some(sidecar.id.as_str())
        } else {
            local_busy_id.as_deref() == Some(sidecar.id.as_str())
        };
        let row_disabled = controls_disabled || row_busy || !sidecar.status.is_running();
        let open_tab = match remote_backend {
            Some(server) => workspace::open_tab_for_remote_sidecar(s, server, &sidecar.id),
            None => workspace::open_tab_for_host_sidecar(s, &sidecar.id),
        };
        let open_badge = open_tab.map(|tab_key| {
            let badge_a11y = format!(
                "{} · {}",
                t("folderSelection.recent.switchToOpenProject"),
                sidecar.name
            );
            theme::open_badge_button(
                &format!("launcher-sidecar-open-{}", sidecar.id),
                t("folderSelection.recent.openBadge"),
                &badge_a11y,
                t("folderSelection.recent.switchToOpenProject"),
                controls_disabled || row_busy,
                screen::action_tx(&scope, move |s: &mut State, tx: &mut Tx| {
                    workspace::select(s, &tab_key, tx);
                }),
            )
        });
        let edit_target = sidecar.clone();
        let edit_label = format!("{} · {}", t("hotkeys.edit"), sidecar.name);
        let edit_btn = theme::sidecar_row_action(
            &format!("sidecar-edit-{}", sidecar.id),
            &theme::PENCIL,
            &edit_label,
            controls_disabled,
            screen::action_tx(&scope, move |s, tx| {
                let in_flight = sidecar_catalog::is_in_flight(s);
                if let Some(l) = s.screen.launcher_mut()
                    && l.sidecar_catalog.open_edit(&edit_target, in_flight)
                {
                    tx.focus("sidecars-form-name", true);
                }
            }),
        );
        let delete_id = sidecar.id.clone();
        let delete_label = format!(
            "{} · {}",
            t("settings.appearance.colorScheme.custom.delete"),
            sidecar.name
        );
        let delete_btn = theme::sidecar_row_action(
            &format!("sidecar-delete-{}", sidecar.id),
            &theme::TRASH,
            &delete_label,
            controls_disabled || mutation_blocked,
            screen::action_tx(&scope, move |s, tx| {
                sidecar_catalog::delete(s, delete_id.clone(), tx);
            }),
        );
        let open_target = sidecar.clone();
        let remote = remote_backend.cloned();
        body = body.child(theme::sidecar_browse_row(
            &row_key,
            &sidecar.name,
            t(status_key),
            open_badge,
            vec![edit_btn, delete_btn],
            row_disabled,
            screen::action_tx(&scope, move |s, tx| match &remote {
                Some(server) => open_or_focus_remote(s, open_target.clone(), server.clone(), tx),
                None => open_or_focus(s, open_target.clone(), tx),
            }),
        ));
    }
    body
}
