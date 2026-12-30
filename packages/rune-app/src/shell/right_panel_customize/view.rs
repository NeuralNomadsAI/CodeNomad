//! Rune presentation layer for the right-panel customization popover.

use super::{
    extensions_view::{extension_section, scoped},
    model::{
        SECTION_AUTOMATIONS, SECTION_BACKGROUND_PROCESSES, SECTION_GOAL, SECTION_JOBS, SECTION_MCP,
        SECTION_PERMISSIONS, SECTION_PLUGINS, SECTION_PROVIDER_USAGE, SECTION_TOKENS, tab_id,
    },
    persistence::{current, mutate, reset},
    state::{Visibility, dispatch_missions_activation},
};
use crate::{State, strings::t, workspace::RightPanelTab};
use rune::{El, Tx};
use rune_theme_codenomad::{status_panel, toggle_sweep::Timing, window_frame::InlineConfirm};
use std::rc::Rc;

pub(crate) fn tab_label(tab: RightPanelTab) -> &'static str {
    t(match tab {
        RightPanelTab::Status => "instanceShell.rightPanel.tabs.status",
        RightPanelTab::Files => "instanceShell.rightPanel.tabs.files",
        RightPanelTab::Missions => "instanceShell.rightPanel.tabs.missions",
    })
}

pub(crate) fn section_label(id: &str) -> &'static str {
    t(match id {
        SECTION_GOAL => "instanceShell.goal.label",
        SECTION_AUTOMATIONS => "instanceShell.automations.label",
        SECTION_TOKENS => "instanceShell.rightPanel.sections.tokens",
        SECTION_PERMISSIONS => "permissions.title",
        SECTION_PROVIDER_USAGE => "providerUsage.title",
        SECTION_BACKGROUND_PROCESSES => "instanceShell.rightPanel.sections.backgroundProcesses",
        SECTION_JOBS => "jobStatus.title",
        SECTION_MCP => "instanceShell.rightPanel.sections.mcp",
        SECTION_PLUGINS => "instanceShell.rightPanel.sections.plugins",
        _ => "instanceShell.rightPanel.tabs.status",
    })
}

pub(in crate::shell) fn popover_view(
    s: &State,
    panel_width: f32,
    floating: bool,
    touch: bool,
    available_tabs: &[RightPanelTab],
    available_sections: &[&'static str],
) -> Option<El> {
    let state = &s.status_services.customize;
    if !state.popover_open {
        return None;
    }

    let config = current();
    enum CustomizeTab {
        Core(RightPanelTab),
        Script(Box<codenomad_client::panel_scripts::Package>),
    }
    let raw_tab_entries: Vec<(String, CustomizeTab)> = {
        let core = available_tabs
            .iter()
            .copied()
            .map(|tab| (tab_id(tab).to_owned(), CustomizeTab::Core(tab)));
        core.chain(
            s.panel_scripts
                .installed()
                .iter()
                .cloned()
                .map(|pkg| (pkg.id.clone(), CustomizeTab::Script(Box::new(pkg)))),
        )
        .collect()
    };
    let ordered_tab_entries = config.order_tab_entries(raw_tab_entries);
    let displayed_tab_ids: Vec<String> = ordered_tab_entries
        .iter()
        .map(|(id, _)| id.clone())
        .collect();
    let ordered_sections = config.ordered_all_sections(available_sections);
    let visible_sections = config.ordered_visible_sections(available_sections);
    let visible_section_count = visible_sections.len();

    let available: Rc<[_]> = Rc::from(available_sections);
    let scope = s.input_scope.clone();
    let set_visibility = move |s: &mut State, choices: Vec<Visibility>, on: bool, tx: &mut Tx| {
        if !s.current_scope(&scope) || !s.status_services.customize.popover_open {
            return;
        }
        let current_tab = super::super::right_panel::effective_active_tab(s);
        let hide_current = !on && choices.contains(&Visibility::Tab(current_tab));
        if mutate(|cfg| {
            let mut changed = false;
            for choice in choices {
                changed |= match choice {
                    Visibility::Tab(tab) => cfg.set_tab_hidden(tab_id(tab), !on),
                    Visibility::Section(id) => cfg.set_section_hidden(&available, id, !on),
                };
            }
            changed
        }) {
            if hide_current && crate::workspace::saved_right_panel_tab(s) == Some(current_tab) {
                let fallback = super::super::right_panel::effective_active_tab(s);
                crate::workspace::set_right_panel_tab(s, fallback);
            }
            tx.instant();
        }
    };
    let decorate = |button, choice, visible: bool, skip| {
        if touch || skip {
            button
        } else {
            let toggle = set_visibility.clone();
            state.sweep.control(
                button,
                "right-panel-customization",
                choice,
                visible,
                Timing::Live,
                move |s, tx| toggle(s, vec![choice], !visible, tx),
                set_visibility.clone(),
            )
        }
    };
    let make_tab_move = |id: String, scroll_key: String| -> Option<status_panel::Move<State>> {
        if displayed_tab_ids.len() <= 1 {
            return None;
        }
        let scope_move = s.input_scope.clone();
        let all_ids = displayed_tab_ids.clone();
        Some(Rc::new(move |s: &mut State, step: i8, tx: &mut Tx| {
            if s.current_scope(&scope_move) {
                let refs: Vec<&str> = all_ids.iter().map(String::as_str).collect();
                if mutate(|cfg| cfg.move_tab(&refs, &id, step)) {
                    tx.scroll_into_view_in("right-panel-customization-popover", scroll_key.clone());
                    tx.instant();
                }
            }
        }))
    };
    let mut rows = Vec::new();
    for (entry_id, entry) in ordered_tab_entries {
        match entry {
            CustomizeTab::Core(RightPanelTab::Status) => {
                let scope = s.input_scope.clone();
                rows.push(status_panel::customization_status_parent_row_movable(
                    tab_label(RightPanelTab::Status),
                    state.status_group_expanded,
                    move |s: &mut State, _tx| {
                        if s.current_scope(&scope) {
                            s.status_services.customize.status_group_expanded =
                                !s.status_services.customize.status_group_expanded;
                        }
                    },
                    make_tab_move(entry_id, "right-panel-customize-status-group".to_owned()),
                ));
                if state.status_group_expanded {
                    let displayed: Vec<&'static str> = ordered_sections.clone();
                    for section_id in displayed.iter().copied() {
                        let visible = !config.is_section_hidden(section_id);
                        let disable_hide = visible && visible_section_count <= 1;
                        let label = section_label(section_id);
                        let toggle = set_visibility.clone();
                        let choice = Visibility::Section(section_id);
                        let scope_move = s.input_scope.clone();
                        let moved = displayed.clone();
                        let section_row_key = format!("customize-section-{section_id}");
                        let on_move: status_panel::Move<State> = Rc::new(move |s, step, tx| {
                            if s.current_scope(&scope_move)
                                && mutate(|cfg| cfg.move_status_section(&moved, section_id, step))
                            {
                                tx.scroll_into_view_in(
                                    "right-panel-customization-popover",
                                    section_row_key.clone(),
                                );
                                tx.instant();
                            }
                        });

                        let button = status_panel::customization_item_row(
                            format!("customize-section-{section_id}"),
                            label,
                            visible,
                            disable_hide,
                            false,
                            true,
                            move |s: &mut State, tx| {
                                toggle(s, vec![choice], !visible, tx);
                            },
                            Some(on_move),
                        );
                        rows.push(decorate(button, choice, visible, disable_hide));
                    }
                }
            }
            CustomizeTab::Core(tab) => {
                let id = tab_id(tab);
                let visible = !config.is_tab_hidden(id);
                let choice = Visibility::Tab(tab);
                let toggle = set_visibility.clone();
                let toggle_scope = s.input_scope.clone();
                let button = status_panel::customization_item_row(
                    format!("customize-tab-{id}"),
                    tab_label(tab),
                    visible,
                    false,
                    false,
                    false,
                    move |s: &mut State, tx| {
                        if tab == RightPanelTab::Missions && visible {
                            if s.current_scope(&toggle_scope)
                                && s.status_services.customize.popover_open
                            {
                                s.status_services.customize.confirm_disable_missions = true;
                                tx.instant();
                            }
                        } else if tab == RightPanelTab::Missions {
                            if s.current_scope(&toggle_scope)
                                && s.status_services.customize.popover_open
                            {
                                s.status_services.customize.confirm_disable_missions = false;
                                toggle(s, vec![choice], true, tx);
                                dispatch_missions_activation(s, true);
                            }
                        } else {
                            toggle(s, vec![choice], !visible, tx);
                        }
                    },
                    make_tab_move(entry_id, format!("customize-tab-{id}")),
                );
                rows.push(decorate(
                    button,
                    choice,
                    visible,
                    tab == RightPanelTab::Missions,
                ));
                if tab == RightPanelTab::Missions && visible && state.confirm_disable_missions {
                    let title = t("alertDialog.fallbackTitle.warning");
                    let message = t("missions.activation.disableConfirm");
                    let confirm_toggle = set_visibility.clone();
                    let confirm_scope = s.input_scope.clone();
                    let cancel_scope = s.input_scope.clone();
                    rows.push(
                        InlineConfirm::new("customize-missions-disable-confirm-dialog", title)
                            .message(message)
                            .focus_return("customize-tab-missions")
                            .cancel_tx(t("alertDialog.actions.cancel"), move |s: &mut State, tx| {
                                if s.current_scope(&cancel_scope) {
                                    s.status_services.customize.confirm_disable_missions = false;
                                    tx.return_focus("customize-tab-missions", tx.focus_visible());
                                    tx.instant();
                                }
                            })
                            .cancel_key("customize-missions-disable-cancel")
                            .confirm_primary_tx(
                                t("alertDialog.actions.confirm"),
                                move |s: &mut State, tx| {
                                    if s.current_scope(&confirm_scope)
                                        && s.status_services.customize.popover_open
                                    {
                                        s.status_services.customize.confirm_disable_missions =
                                            false;
                                        confirm_toggle(
                                            s,
                                            vec![Visibility::Tab(RightPanelTab::Missions)],
                                            false,
                                            tx,
                                        );
                                        dispatch_missions_activation(s, false);
                                        tx.return_focus(
                                            "customize-tab-missions",
                                            tx.focus_visible(),
                                        );
                                    }
                                },
                            )
                            .confirm_key("customize-missions-disable-confirm")
                            .build(),
                    );
                }
            }
            CustomizeTab::Script(package) => {
                let host = &s.panel_scripts;
                let (key, name, enabled) = (
                    format!("customize-tab-extension-{}", package.id),
                    package.name.clone(),
                    package.enabled,
                );
                let toggle = scoped(s, move |s, wake| {
                    s.panel_scripts.set_enabled(&package, !enabled, wake)
                });
                rows.push(status_panel::customization_item_row(
                    key.clone(),
                    &name,
                    enabled,
                    !host.can_review(),
                    false,
                    false,
                    move |s: &mut State, tx| toggle(s, tx),
                    make_tab_move(entry_id, key),
                ));
            }
        }
    }

    let extensions = extension_section(s);

    let scope_reset = s.input_scope.clone();
    let scope_dismiss = s.input_scope.clone();
    Some(status_panel::customization_popover(
        t("instanceShell.rightPanel.customize.title"),
        panel_width,
        floating,
        touch,
        rows,
        t("instanceShell.rightPanel.customize.reset"),
        move |s: &mut State, tx| {
            if s.current_scope(&scope_reset) {
                s.status_services.customize.confirm_disable_missions = false;
                reset();
                tx.instant();
            }
        },
        move |s: &mut State, tx| {
            if s.current_scope(&scope_dismiss) {
                s.status_services.customize.popover_open = false;
                s.status_services.customize.confirm_disable_missions = false;
                s.panel_scripts.forget_pending();
                tx.return_focus("right-panel-customize-toggle", tx.focus_visible());
            }
        },
        extensions,
    ))
}
