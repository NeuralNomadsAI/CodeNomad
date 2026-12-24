//! Right-panel Status: Plugins add-source form and removal confirmation.
use super::plugins::PluginsPanel;
use crate::{State, screen, strings::t};
use codenomad_client::plugins::{RemovalTarget, Scope, Snapshot};
use rune::{El, col};
use rune_theme_codenomad::{
    Space,
    button::Button,
    form_controls, info_trigger,
    layout::{self, Layout},
    primitives, shell,
};

pub(super) fn add_source_panel(s: &State, panel: &PluginsPanel, locked: bool) -> El {
    let project_available = panel
        .snapshot
        .as_ref()
        .is_some_and(Snapshot::project_available);
    let can_submit = !locked && !panel.add_spec.text.trim().is_empty();
    let scope_help = if panel.add_scope == Scope::Project {
        format!(
            "{}\n{}",
            t("instanceServiceStatus.plugins.sources.trust"),
            t("instanceServiceStatus.plugins.sources.projectWarning")
        )
    } else {
        t("instanceServiceStatus.plugins.sources.trust").to_owned()
    };
    let info = info_trigger::tip(
        t("instanceServiceStatus.plugins.sources.addTitle"),
        &scope_help,
        panel.add_info_open,
        screen::action(&s.input_scope, |s| {
            s.status_services.plugins.add_info_open = !s.status_services.plugins.add_info_open;
        }),
    )
    .key("plugins-add-info");

    let edit_scope = s.input_scope.clone();
    let input = layout::hinted_field(
        &panel.add_spec,
        t("instanceServiceStatus.plugins.sources.specPlaceholder"),
    )
    .label(t("instanceServiceStatus.plugins.sources.spec"))
    .disabled(locked)
    .on_edit(move |s: &mut State| {
        if s.current_scope(&edit_scope) {
            &mut s.status_services.plugins.add_spec
        } else {
            *s.rejected_edit = rune::TextEdit::new("");
            &mut s.rejected_edit
        }
    })
    .on_submit(screen::action_tx(&s.input_scope, |s, _| {
        let wake = s.wake.clone();
        s.status_services.plugins.submit_add(&wake);
    }));

    let mut form = rune_theme_codenomad::card::Card::inset()
        .key("plugins-add-card")
        .separate(Space::Xs)
        .child(shell::service_heading_row(
            t("instanceServiceStatus.plugins.sources.addTitle"),
            [
                info,
                rune_theme_codenomad::window_control::close_button_with_disabled(
                    rune_theme_codenomad::window_control::CloseKind::Dismiss,
                    t("settings.providers.actions.close"),
                    panel.write_active,
                    screen::action_tx(&s.input_scope, |s, _| {
                        s.status_services.plugins.open_add();
                    }),
                )
                .key("plugins-add-close"),
            ],
        ))
        .child(
            form_controls::build_text_input(input)
                .literal_direction()
                .key("plugins-add-spec"),
        )
        .child(shell::panel_title(t(
            "instanceServiceStatus.plugins.sources.scope",
        )))
        .child(
            rune_theme_codenomad::selection_controls::RadioGroup::new(
                "plugins-add-scope",
                t("instanceServiceStatus.plugins.sources.scope"),
            )
            .horizontal()
            .disabled(locked)
            .item(
                rune_theme_codenomad::selection_controls::Radio::new(
                    "global",
                    t(Scope::Global.i18n_key()),
                    panel.add_scope == Scope::Global,
                )
                .key("plugins-add-scope-global"),
            )
            .item(
                rune_theme_codenomad::selection_controls::Radio::new(
                    "project",
                    t(Scope::Project.i18n_key()),
                    panel.add_scope == Scope::Project,
                )
                .disabled(!project_available)
                .key("plugins-add-scope-project"),
            )
            .on_select({
                let scope = s.input_scope.clone();
                move |s: &mut State, index, _| {
                    if !s.current_scope(&scope) {
                        return;
                    }
                    let next = if index == 0 {
                        Scope::Global
                    } else {
                        Scope::Project
                    };
                    s.status_services.plugins.set_add_scope(next);
                }
            })
            .build(),
        );
    if let Some(err) = &panel.add_error {
        form =
            form.child(rune_theme_codenomad::feedback::inline_error(err).key("plugins-add-error"));
    }
    let submit_label = if panel.write_active {
        t("instanceServiceStatus.plugins.sources.adding")
    } else {
        t("instanceServiceStatus.plugins.sources.submit")
    };
    form = form.child(
        Button::primary(submit_label)
            .disabled(!can_submit)
            .key("plugins-add-submit")
            .on_press(screen::action(&s.input_scope, |s| {
                let wake = s.wake.clone();
                s.status_services.plugins.submit_add(&wake);
            }))
            .build(),
    );
    form.build()
}

pub(super) fn remove_confirm_card(
    s: &State,
    removal: &RemovalTarget,
    locked: bool,
    ready: bool,
) -> El {
    let scope_label = t(removal.scope.i18n_key());
    let action = t("instanceServiceStatus.plugins.sources.remove").replace("{scope}", scope_label);
    let mut detail = format!(
        "{}\n{}",
        removal.target,
        t("instanceServiceStatus.plugins.sources.removeWarning")
    );
    if removal.scope == Scope::Global {
        detail.push('\n');
        detail.push_str(t(
            "instanceServiceStatus.plugins.sources.removeGlobalWarning",
        ));
    }
    detail.push('\n');
    detail.push_str(t("instanceServiceStatus.plugins.sources.removeRecovery"));
    let modal_scope = s.input_scope.clone();
    let body = col()
        .full_width()
        .separate(Space::Sm)
        .child(primitives::caption(&detail))
        .child(rune_theme_codenomad::button::confirm_footer(
            layout::button_tx(
                t("settings.providers.actions.close"),
                false,
                screen::action_tx(&s.input_scope, |s, tx| {
                    s.status_services.plugins.cancel_remove_confirm(tx);
                }),
            )
            .key("plugins-remove-cancel")
            .autofocus(),
            layout::danger_button(
                &action,
                locked || !ready,
                screen::action(&s.input_scope, |s| {
                    let wake = s.wake.clone();
                    s.status_services.plugins.confirm_and_remove(&wake);
                }),
            )
            .key("plugins-remove-confirm"),
        ));
    rune_theme_codenomad::status_panel::plugin_dialog(
        "plugins-remove-dialog",
        &action,
        Some(&detail),
        None,
        body,
        move |s: &mut State, tx| {
            if s.input_scope == modal_scope {
                s.status_services.plugins.cancel_remove_confirm(tx);
            }
        },
    )
}
