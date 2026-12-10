use super::super::plugins::{CATALOG_CLOSE, CONFIRM_CANCEL};
use crate::{
    State, screen,
    settings::integrations::{CatalogView, catalog_body},
    strings::t,
};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space,
    layout::{self, Layout},
    status_panel,
};

pub(in crate::shell) fn layers(s: &State, layer: &mut Vec<El>) {
    let panel = &s.status_services.plugins;
    let actions = &panel.integration_actions;
    if actions.catalog_open {
        use rune_theme_codenomad::window_control::{CloseKind, close_button};
        let close = close_button(
            CloseKind::Window,
            t("toastHistory.close"),
            screen::action_tx(&s.input_scope, dismiss),
        )
        .key(CATALOG_CLOSE)
        .autofocus();
        let mut picker_layer = Vec::new();
        let info_scope = s.input_scope.clone();
        let picker_scope = s.input_scope.clone();
        let install_scope = s.input_scope.clone();
        let body = catalog_body(
            CatalogView {
                snapshot: panel.integrations.as_ref(),
                unavailable: !panel.online || panel.failed || panel.integrations_failed,
                reading: !panel.online || panel.reading() || panel.catalog_reading(),
                writable: panel.catalog_writable(),
                project_available: panel.project_available(),
                choices: &actions.choices,
                open_info: actions.open_info.as_deref(),
                open_picker: actions.open_picker.as_deref(),
            },
            &mut picker_layer,
            screen::action(&s.input_scope, |s| {
                s.status_services.plugins.refresh_catalog()
            }),
            move |s: &mut State, id| {
                if s.current_scope(&info_scope) {
                    let info = &mut s.status_services.plugins.integration_actions.open_info;
                    *info = (info.as_deref() != Some(id)).then(|| id.to_owned());
                }
            },
            move |s: &mut State, id, scope| {
                if !s.current_scope(&picker_scope) {
                    return;
                }
                let panel = &mut s.status_services.plugins;
                if !panel.integration_actions.catalog_open {
                    return;
                }
                let writable = panel.catalog_writable();
                let actions = &mut panel.integration_actions;
                if let Some((id, scope)) = id.zip(scope).filter(|_| writable) {
                    actions.choices.set(id, scope);
                }
                actions.open_picker = id
                    .filter(|_| writable && scope.is_none())
                    .map(str::to_owned);
            },
            move |s: &mut State, id, tx| {
                if s.current_scope(&install_scope) {
                    s.status_services.plugins.request_catalog_install(id, tx);
                }
            },
        );
        layer.push(status_panel::plugin_dialog(
            "integration-catalog-dialog",
            t("integrations.catalog.title"),
            None,
            Some(close),
            body,
            screen::action_tx(&s.input_scope, dismiss),
        ));
        layer.extend(picker_layer);
    }
    if let Some((install, ready)) = actions.confirmation() {
        let (title, message, label) = install.prompt();
        let cancel = layout::button_tx(
            t("alertDialog.actions.cancel"),
            false,
            screen::action_tx(&s.input_scope, dismiss),
        )
        .key(CONFIRM_CANCEL)
        .autofocus();
        let confirm = layout::primary_button_tx(
            label,
            !ready || !panel.integrations_writable(),
            screen::action_tx(&s.input_scope, |s, tx| {
                let wake = s.wake.clone();
                s.status_services
                    .plugins
                    .confirm_integration_install(&wake, tx);
            }),
        )
        .key("integration-confirm-install");
        layer.push(status_panel::plugin_dialog(
            "integration-install-dialog",
            title,
            Some(&message),
            None,
            col()
                .full_width()
                .separate(Space::Md)
                .child(text(&message).wrap())
                .child(rune_theme_codenomad::button::confirm_footer(
                    cancel, confirm,
                )),
            screen::action_tx(&s.input_scope, dismiss),
        ));
    }
}

fn dismiss(s: &mut State, tx: &mut Tx) {
    s.status_services.plugins.dismiss_integration_dialog(tx);
}
