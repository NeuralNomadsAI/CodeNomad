//! Inline UI views for one-time Mission creation, editing (`mission.configure`),
//! and deletion confirmation (`mission.delete`).
use super::{
    briefs::Editor as BriefEditor,
    briefs_view,
    directory::Panel,
    one_time::{CreateDraft, DeleteDraft, EditDraft, Mode, to_settings_task_mode},
    task_rows::role_label,
    view::{Scoped, template_label},
};
use crate::strings::{locale, t};
use codenomad_client::{
    missions::{MAX_WATCHED_CONVERSATIONS, TaskMode, Template, WATCHED_INPUT_LIMIT},
    settings::missions::{MissionModelRef, legal_profile_agents},
};
use rune::{El, Tx, text};
use rune_theme_codenomad::{
    TextRole, catalogue, field_kit,
    git_panel::{
        self as theme,
        ButtonLook::{Flat, Submit},
    },
    layout::{self, Layout},
    missions::{self as mtheme, ActionTone, CalloutTone},
    settings as chrome,
};

const ALL_TEMPLATES: [Template; 5] = [
    Template::Custom,
    Template::Debug,
    Template::Wayfinder,
    Template::Delivery,
    Template::Compare,
];

pub(super) fn view<S: 'static>(
    ui: &Panel,
    owner: Scoped<S>,
    on_reader_open: fn(&mut S, &mut Tx),
    layers: &mut Vec<El>,
) -> Option<El> {
    let ctrl = &ui.one_time;
    match ctrl.mode.as_ref()? {
        Mode::Create(draft) => Some(create_view(ui, draft, owner, on_reader_open, layers)),
        Mode::Edit(draft) => Some(edit_view(ui, draft, owner, on_reader_open)),
        Mode::Delete(draft) => Some(delete_view(ui, draft, owner)),
    }
}

fn create_view<S: 'static>(
    ui: &Panel,
    draft: &CreateDraft,
    owner: Scoped<S>,
    on_reader_open: fn(&mut S, &mut Tx),
    layers: &mut Vec<El>,
) -> El {
    let ctrl = &ui.one_time;
    let programmed = draft.calendar.as_deref();
    let busy = ctrl.busy || programmed.is_some() && ui.calendars.busy_mutation();
    let calendar_held = programmed.is_some_and(|calendar| calendar.last_request.is_some());
    let editable =
        !busy && !calendar_held && draft.uncertain_request.is_none() && ui.briefs.mode.is_none();
    let locked = !editable;
    let dark = layout::dark();

    let close_owner = owner.clone();
    let close_btn = mtheme::toolbar_icon_button(
        &mtheme::X_MARK,
        t("missions.control.cancel"),
        ActionTone::Neutral,
        busy,
        false,
        None,
        move |state: &mut S, tx| {
            if let Some(panel) = close_owner.get(state).0 {
                panel.one_time.close();
                panel.briefs.close();
                tx.instant();
            }
        },
    )
    .key("mission-one-time-close");

    let obj_owner = owner.clone();
    let objective_field =
        mtheme::hinted_textarea(&draft.objective, t("missions.create.objectivePlaceholder"))
            .label(t("missions.create.objective"))
            .disabled(locked)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = obj_owner.get(state);
                panel
                    .and_then(|p| match &mut p.one_time.mode {
                        Some(Mode::Create(d)) => Some(&mut d.objective),
                        _ => None,
                    })
                    .unwrap_or(fallback)
            })
            .build(&field_kit(dark))
            .key("mission-one-time-objective");

    let title_owner = owner.clone();
    let title_field = layout::field(&draft.title)
        .label(t("missions.create.title"))
        .disabled(locked)
        .on_edit(move |state: &mut S| {
            let (panel, fallback) = title_owner.get(state);
            panel
                .and_then(|p| match &mut p.one_time.mode {
                    Some(Mode::Create(d)) => Some(&mut d.title),
                    _ => None,
                })
                .unwrap_or(fallback)
        })
        .build(&field_kit(dark))
        .key("mission-one-time-title");

    let notes_owner = owner.clone();
    let notes_field = layout::textarea(&draft.notes)
        .label(t("missions.control.notes"))
        .disabled(locked)
        .on_edit(move |state: &mut S| {
            let (panel, fallback) = notes_owner.get(state);
            panel
                .and_then(|p| match &mut p.one_time.mode {
                    Some(Mode::Create(d)) => Some(&mut d.notes),
                    _ => None,
                })
                .unwrap_or(fallback)
        })
        .build(&field_kit(dark))
        .key("mission-one-time-notes");

    let mut template_row = mtheme::action_bar();
    for tpl in ALL_TEMPLATES {
        let active = draft.template == tpl;
        let tpl_owner = owner.clone();
        template_row = template_row.child(
            theme::button(
                template_label(tpl),
                if active { Submit } else { Flat },
                locked,
                move |state: &mut S, tx| {
                    if let Some(panel) = tpl_owner.get(state).0 {
                        let prefs = panel.one_time.prefs.clone();
                        if let Some(Mode::Create(d)) = &mut panel.one_time.mode {
                            d.set_template(tpl, &prefs);
                        }
                        if tpl == Template::Compare {
                            panel.ensure_one_time_catalog();
                        }
                        tx.instant();
                    }
                },
            )
            .focus_selected(active)
            .key(format!("mission-one-time-template-{tpl:?}")),
        );
    }

    let playbook_owner = owner.clone();
    let pb_tpl = draft.template;
    let pb_mode = draft.task_mode;
    let playbook_btn = mtheme::action_button(
        &mtheme::BOOK_OPEN,
        t("missions.control.template"),
        ActionTone::Neutral,
        false,
        false,
        move |state: &mut S, tx| {
            if let Some(panel) = playbook_owner.get(state).0 {
                panel.open_playbook(pb_tpl, pb_mode, "mission-editor-playbook");
                on_reader_open(state, tx);
                tx.focus("mission-reader-close", tx.focus_visible());
                tx.instant();
            }
        },
    )
    .key("mission-editor-playbook");

    let mut mode_row = mtheme::action_bar();
    for (mode, key) in [
        (TaskMode::Native, "missions.taskMode.native"),
        (TaskMode::Independent, "missions.taskMode.independent"),
    ] {
        let active = draft.task_mode == mode;
        let mode_owner = owner.clone();
        mode_row = mode_row.child(
            theme::button(
                t(key),
                if active { Submit } else { Flat },
                locked,
                move |state: &mut S, tx| {
                    if let Some(panel) = mode_owner.get(state).0
                        && let Some(Mode::Create(d)) = &mut panel.one_time.mode
                    {
                        d.set_task_mode(mode);
                        tx.instant();
                    }
                },
            )
            .focus_selected(active)
            .key(format!("mission-one-time-task-mode-{mode:?}")),
        );
    }

    let profiles_toggle_owner = owner.clone();
    let profiles_toggle = theme::button(
        t("missions.create.agents"),
        Flat,
        false,
        move |state: &mut S, tx| {
            if let Some(panel) = profiles_toggle_owner.get(state).0 {
                let opening = match &mut panel.one_time.mode {
                    Some(Mode::Create(d)) => {
                        d.profiles_open = !d.profiles_open;
                        d.profiles_open
                    }
                    _ => false,
                };
                if opening {
                    panel.ensure_one_time_catalog();
                }
                tx.instant();
            }
        },
    )
    .expanded(draft.profiles_open)
    .key("mission-one-time-profiles-toggle");

    let start_owner = owner.clone();
    let start_label = t("missions.scheduling.startOnCreation");
    let start_checkbox = chrome::checkbox_cell(
        start_label.into(),
        draft.start_on_creation,
        locked,
        move |state: &mut S| {
            if let Some(panel) = start_owner.get(state).0
                && let Some(Mode::Create(d)) = &mut panel.one_time.mode
            {
                d.start_on_creation = !d.start_on_creation;
            }
        },
    )
    .key("mission-one-time-start");

    let goal_owner = owner.clone();
    let goal_label = t("missions.scheduling.coordinatorGoal");
    let goal_checkbox = chrome::checkbox_cell(
        goal_label.into(),
        draft.coordinator_goal,
        locked,
        move |state: &mut S| {
            if let Some(panel) = goal_owner.get(state).0
                && let Some(Mode::Create(d)) = &mut panel.one_time.mode
            {
                d.coordinator_goal = !d.coordinator_goal;
            }
        },
    )
    .key("mission-one-time-goal");

    let mut body = mtheme::editor_body()
        .child(briefs_view::choose_button(
            BriefEditor::Create,
            locked,
            owner.clone(),
        ))
        .child(mtheme::editor_field_label(t("missions.create.objective")))
        .child(objective_field)
        .child(mtheme::editor_field_label(t("missions.create.title")))
        .child(title_field)
        .child(mtheme::editor_field_label(t("missions.control.notes")))
        .child(notes_field)
        .child(mtheme::editor_field_label(t("missions.control.template")))
        .child(template_row)
        .child(
            text(t(template_description_key(draft.template)))
                .text_role(TextRole::Small)
                .wrap_anywhere(),
        )
        .child(mtheme::action_bar().child(playbook_btn))
        .child(mtheme::editor_field_label(t("missions.taskMode.label")))
        .child(mode_row)
        .child(mtheme::action_bar().child(profiles_toggle));

    if draft.profiles_open {
        body = body.child(profiles_section(ui, draft, locked, owner.clone()));
    }

    body = body.child(chrome::setting_row_with_info(
        start_label,
        None,
        start_checkbox,
    ));
    if let Some(calendar) = programmed {
        body = body
            .child(mtheme::editor_field_label(t("missions.scheduling.when")))
            .child(super::calendars::schedule_view(
                &calendar.schedule,
                locked,
                owner.clone(),
            ))
            .child(coordinator_picker(
                &calendar.coordinator,
                locked,
                owner.clone(),
                layers,
            ));
    } else {
        body = body
            .child(chrome::setting_row_with_info(
                goal_label,
                None,
                goal_checkbox,
            ))
            .child(followed_sources(draft, locked, owner.clone()));
        if !ui.calendars.unavailable {
            let schedule_owner = owner.clone();
            body = body
                .child(mtheme::editor_field_label(t("missions.scheduling.when")))
                .child(
                    mtheme::action_bar().child(
                        theme::button(
                            t("missions.scheduling.group.schedule"),
                            Flat,
                            locked || ui.calendars.busy_mutation(),
                            move |state, tx| {
                                if let Some(panel) = schedule_owner.get(state).0 {
                                    panel.schedule_new_mission();
                                    tx.instant();
                                }
                            },
                        )
                        .key("mission-create-schedule"),
                    ),
                );
        }
    }

    if let Some(err_key) = draft.validation_error.or_else(|| draft.compare_error()) {
        let label = if err_key == "missions.recurrence.sourceInputTooLong" {
            catalogue::format(
                locale(),
                err_key,
                &[("limit", &WATCHED_INPUT_LIMIT.to_string())],
            )
        } else {
            t(err_key).to_owned()
        };
        body = body.child(
            mtheme::callout(&label, CalloutTone::Danger, "alert")
                .key("mission-one-time-validation-error"),
        );
    }
    let calendar_feedback = programmed.and(ui.calendars.feedback);
    if let Some(err_key) = calendar_feedback.or(ctrl.error) {
        body = body.child(
            mtheme::callout(t(err_key), CalloutTone::Danger, "alert").key("mission-one-time-error"),
        );
    }
    if let Some(note_key) = ctrl.status_note {
        body = body.child(
            mtheme::callout(t(note_key), CalloutTone::Info, "status")
                .key("mission-one-time-status"),
        );
    }

    let mut footer = layout::action_row();
    if draft.uncertain_request.is_some() {
        let rec_owner = owner.clone();
        footer = footer.child(
            theme::button(
                t("missionsPanel.action.checkStatus"),
                Submit,
                busy,
                move |state: &mut S, tx| {
                    if let Some(panel) = rec_owner.get(state).0 {
                        panel.reconcile_one_time_creation();
                        tx.instant();
                    }
                },
            )
            .key("mission-one-time-reconcile"),
        );
    } else {
        footer = footer.child(briefs_view::save_button(
            BriefEditor::Create,
            locked || draft.objective.text.trim().is_empty(),
            owner.clone(),
        ));
        let submit_disabled = busy
            || ui.briefs.mode.is_some()
            || !calendar_held
                && ((programmed.is_none() && draft.followed.loading())
                    || draft.objective.text.trim().is_empty()
                    || draft.compare_error().is_some());
        let submit_owner = owner.clone();
        footer = footer.child(
            theme::button(
                t(if calendar_held {
                    "missionsPanel.reader.retry"
                } else {
                    "missions.create.submit"
                }),
                Submit,
                submit_disabled,
                move |state: &mut S, tx| {
                    if let Some(panel) = submit_owner.get(state).0 {
                        panel.submit_one_time();
                        tx.instant();
                    }
                },
            )
            .key("mission-one-time-submit"),
        );
    }
    let cancel_owner = owner;
    footer = footer.child(
        theme::button(
            t("missions.control.cancel"),
            Flat,
            busy,
            move |state: &mut S, tx| {
                if let Some(panel) = cancel_owner.get(state).0 {
                    panel.one_time.close();
                    panel.briefs.close();
                    tx.instant();
                }
            },
        )
        .key("mission-one-time-cancel"),
    );

    mtheme::editor_card(t("missions.control.create"), close_btn)
        .key("mission-one-time-editor")
        .role("region")
        .label(t("missions.control.create"))
        .child(body.child(footer))
}

fn coordinator_picker<S: 'static>(
    choice: &super::calendars::CoordinatorChoice,
    locked: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let label = t("missions.scheduling.coordinatorMode");
    let mut group = mtheme::column().child(mtheme::editor_field_label(label));
    let mut actions = layout::action_row();
    for (existing, key) in [
        (false, "missions.scheduling.coordinatorNew"),
        (true, "missions.scheduling.coordinatorExisting"),
    ] {
        let owner = owner.clone();
        let selected = existing == choice.existing;
        actions = actions.child(
            theme::button(
                t(key),
                if selected { Submit } else { Flat },
                locked,
                move |state, tx| {
                    if let Some(panel) = owner.get(state).0
                        && let Some(choice) = panel.coordinator_choice()
                    {
                        let changed = choice.existing != existing;
                        choice.use_existing(existing);
                        if changed && existing && choice.rows.is_empty() {
                            panel.load_calendar_coordinators();
                        }
                        tx.instant();
                    }
                },
            )
            .focus_selected(selected)
            .key(key),
        );
    }
    group = group.child(actions);
    if !choice.existing {
        return group;
    }
    let describe = |row: &codenomad_client::catalog::Session| format!("{} ({})", row.title, row.id);
    let labels: Vec<_> = choice.rows.iter().map(describe).collect();
    let options: Vec<_> = labels.iter().map(String::as_str).collect();
    let ids: Vec<_> = choice.rows.iter().map(|row| row.id.clone()).collect();
    let current = choice.selected.as_ref().map(describe);
    let is_open = choice.picker_open;
    let toggle_owner = owner.clone();
    let close_owner = owner.clone();
    let choose_owner = owner.clone();
    let picker = chrome::wide_picker(
        "mission-calendar-coordinator",
        t("missions.scheduling.coordinatorSelect"),
        &options,
    )
    .current(current.as_deref())
    .open(is_open)
    .disabled(locked || choice.rows.is_empty())
    .on_toggle(move |state: &mut S| {
        if let Some(choice) = toggle_owner
            .get(state)
            .0
            .and_then(Panel::coordinator_choice)
        {
            choice.picker_open = !is_open;
        }
    })
    .on_close(move |state: &mut S| {
        if let Some(choice) = close_owner.get(state).0.and_then(Panel::coordinator_choice) {
            choice.picker_open = false;
        }
    })
    .on_choose(move |state: &mut S, label, _| {
        if let Some(choice) = choose_owner
            .get(state)
            .0
            .and_then(Panel::coordinator_choice)
            && let Some(index) = labels.iter().position(|value| value == label)
        {
            choice.select(&ids[index]);
        }
    });
    group = group.child(chrome::build_stacked_picker(picker, layers));
    if choice.busy() {
        group = group.child(theme::note(t("missions.control.form.loading"), "status"));
    } else if choice.failed || choice.has_more() || choice.rows.is_empty() {
        let label = if choice.failed {
            "missionsPanel.reader.retry"
        } else if choice.has_more() {
            "missions.scheduling.moreSources"
        } else {
            "missions.control.refresh"
        };
        group = group.child(layout::action_row().child(theme::button(
            t(label),
            Flat,
            locked,
            move |state, tx| {
                if let Some(panel) = owner.get(state).0 {
                    panel.load_calendar_coordinators();
                    tx.instant();
                }
            },
        )));
    }
    group
}

fn followed_sources<S: 'static>(draft: &CreateDraft, locked: bool, owner: Scoped<S>) -> El {
    let sources = &draft.followed;
    let toggle_owner = owner.clone();
    let open = sources.open;
    let mut group = rune::col()
        .separate(rune_theme_codenomad::Space::Xs)
        .child(mtheme::editor_field_label(t("missions.followed.title")));
    let choice = |row: &codenomad_client::catalog::Session, selected: bool| {
        let owner = owner.clone();
        let id = row.id.clone();
        chrome::checkbox_cell(
            row.title.clone(),
            selected,
            locked
                || (!selected
                    && (sources.loading() || sources.selected.len() >= MAX_WATCHED_CONVERSATIONS)),
            move |state: &mut S| {
                if let Some(panel) = owner.get(state).0
                    && !panel.one_time.busy
                    && let Some(Mode::Create(draft)) = &mut panel.one_time.mode
                    && draft.uncertain_request.is_none()
                {
                    draft.followed.toggle(&id, &panel.backend, &panel.wake);
                    draft.validation_error = None;
                }
            },
        )
        .key(format!("mission-followed-{}", row.id))
    };
    for row in &sources.selected {
        group = group.child(choice(row, true));
    }
    group = group.child(
        theme::button(
            t("missions.followed.add"),
            Flat,
            locked || (!open && sources.selected.len() >= MAX_WATCHED_CONVERSATIONS),
            move |state: &mut S, tx| {
                if let Some(panel) = toggle_owner.get(state).0
                    && let Some(Mode::Create(draft)) = &mut panel.one_time.mode
                {
                    draft.followed.open = !open;
                    if !open {
                        panel.load_followed_sources(false);
                    }
                    tx.instant();
                }
            },
        )
        .expanded(open)
        .key("mission-followed-picker"),
    );
    if !open {
        return group;
    }
    if let Some(page) = &sources.page {
        let mut rows = mtheme::followed_source_list().key("mission-followed-choices");
        for row in page.rows.iter().filter(|row| {
            !sources
                .selected
                .iter()
                .any(|selected| selected.id == row.id)
        }) {
            rows = rows.child(choice(row, false));
        }
        group = group.child(rows);
    }
    if sources.failed {
        group = group.child(mtheme::callout(
            t("missions.scheduling.sourcesUnavailable"),
            CalloutTone::Danger,
            "alert",
        ));
    }
    if sources.loading() {
        group = group.child(theme::note(t("missions.control.reader.loading"), "status"));
    } else if sources.failed
        || sources
            .page
            .as_ref()
            .is_some_and(|page| page.next.is_some())
    {
        let more = sources
            .page
            .as_ref()
            .is_some_and(|page| page.next.is_some());
        let label = if sources.failed {
            "missionsPanel.reader.retry"
        } else {
            "missions.scheduling.moreSources"
        };
        group = group.child(
            theme::button(t(label), Flat, locked, move |state: &mut S, tx| {
                if let Some(panel) = owner.get(state).0 {
                    panel.load_followed_sources(more);
                    tx.instant();
                }
            })
            .key("mission-followed-next"),
        );
    }
    group
}

fn profiles_section<S: 'static>(
    ui: &Panel,
    draft: &CreateDraft,
    locked: bool,
    owner: Scoped<S>,
) -> El {
    let ctrl = &ui.one_time;
    let mut box_el = mtheme::inset_box().key("mission-one-time-profiles");
    if ctrl.catalog_loading {
        return box_el.child(theme::note(t("missions.control.form.loading"), "status"));
    }
    if ctrl.catalog_failed {
        let retry_owner = owner.clone();
        box_el = box_el
            .child(mtheme::callout(
                t("missions.control.profiles.error"),
                CalloutTone::Warning,
                "status",
            ))
            .child(
                layout::action_row().child(
                    theme::button(
                        t("missionsPanel.reader.retry"),
                        Flat,
                        false,
                        move |state: &mut S, tx| {
                            if let Some(panel) = retry_owner.get(state).0 {
                                panel.ensure_one_time_catalog();
                                tx.instant();
                            }
                        },
                    )
                    .key("mission-one-time-catalog-retry"),
                ),
            );
    }

    let settings_mode = to_settings_task_mode(draft.task_mode);
    let default_label = t("missions.control.execution.nativeDefault");

    for role in std::iter::once("coordinator").chain(draft.template.allowed_roles().iter().copied())
    {
        let current = draft.execution_for(role);
        let role_name = role_label(role);
        let agent_val = current
            .as_ref()
            .and_then(|e| e.agent.as_deref())
            .unwrap_or(default_label);
        let model_val = current
            .as_ref()
            .and_then(|e| e.model.as_ref())
            .map(|m| {
                ctrl.catalog
                    .as_ref()
                    .and_then(|cat| {
                        cat.all_model_names
                            .get(&(m.provider_id.clone(), m.id.clone()))
                            .cloned()
                    })
                    .unwrap_or_else(|| format!("{}/{}", m.provider_id, m.id))
            })
            .unwrap_or_else(|| default_label.to_owned());

        let legal_agents: Vec<String> = ctrl
            .catalog
            .as_ref()
            .map(|cat| {
                legal_profile_agents(&cat.agents, role == "coordinator", settings_mode)
                    .into_iter()
                    .map(|a| a.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let next_agent = cycle_optional(
            &legal_agents,
            current.as_ref().and_then(|e| e.agent.as_deref()),
        );

        let model_choices: Vec<MissionModelRef> = ctrl
            .catalog
            .as_ref()
            .map(|cat| {
                cat.models
                    .iter()
                    .map(|m| MissionModelRef {
                        provider_id: m.provider_id.clone(),
                        id: m.id.clone(),
                        variant: None,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let next_model = cycle_model(
            &model_choices,
            current.as_ref().and_then(|e| e.model.as_ref()),
        );

        let agent_owner = owner.clone();
        let agent_role = role.to_owned();
        let agent_btn = theme::button(
            format!("{}: {agent_val}", t("missions.control.execution.agent")),
            Flat,
            locked || legal_agents.is_empty(),
            move |state: &mut S, tx| {
                if let Some(panel) = agent_owner.get(state).0
                    && let Some(Mode::Create(d)) = &mut panel.one_time.mode
                {
                    d.set_role_agent(&agent_role, next_agent.clone());
                    tx.instant();
                }
            },
        )
        .key(format!("mission-one-time-agent-{role}"));

        let model_owner = owner.clone();
        let model_role = role.to_owned();
        let model_btn = theme::button(
            format!("{}: {model_val}", t("missions.control.execution.model")),
            Flat,
            locked || model_choices.is_empty(),
            move |state: &mut S, tx| {
                if let Some(panel) = model_owner.get(state).0
                    && let Some(Mode::Create(d)) = &mut panel.one_time.mode
                {
                    d.set_role_model(&model_role, next_model.clone());
                    tx.instant();
                }
            },
        )
        .key(format!("mission-one-time-model-{role}"));

        box_el = box_el
            .child(mtheme::editor_field_label(&role_name))
            .child(mtheme::action_bar().child(agent_btn).child(model_btn));
    }
    box_el
}

fn edit_view<S: 'static>(
    ui: &Panel,
    draft: &EditDraft,
    owner: Scoped<S>,
    on_reader_open: fn(&mut S, &mut Tx),
) -> El {
    let ctrl = &ui.one_time;
    let busy = ctrl.busy;
    let locked = busy
        || !draft.bodies_ready
        || draft.loading_bodies
        || draft.load_failed
        || ui.briefs.mode.is_some();
    let dark = layout::dark();

    let close_owner = owner.clone();
    let close_btn = mtheme::toolbar_icon_button(
        &mtheme::X_MARK,
        t("missions.control.cancel"),
        ActionTone::Neutral,
        busy,
        false,
        None,
        move |state: &mut S, tx| {
            if let Some(panel) = close_owner.get(state).0 {
                panel.one_time.close();
                panel.briefs.close();
                tx.instant();
            }
        },
    )
    .key("mission-one-time-close");

    let obj_owner = owner.clone();
    let objective_field =
        mtheme::hinted_textarea(&draft.objective, t("missions.create.objectivePlaceholder"))
            .label(t("missions.create.objective"))
            .disabled(locked)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = obj_owner.get(state);
                panel
                    .and_then(|p| match &mut p.one_time.mode {
                        Some(Mode::Edit(d)) => Some(&mut d.objective),
                        _ => None,
                    })
                    .unwrap_or(fallback)
            })
            .build(&field_kit(dark))
            .key("mission-one-time-objective");

    let notes_owner = owner.clone();
    let notes_field = layout::textarea(&draft.notes)
        .label(t("missions.control.notes"))
        .disabled(locked)
        .on_edit(move |state: &mut S| {
            let (panel, fallback) = notes_owner.get(state);
            panel
                .and_then(|p| match &mut p.one_time.mode {
                    Some(Mode::Edit(d)) => Some(&mut d.notes),
                    _ => None,
                })
                .unwrap_or(fallback)
        })
        .build(&field_kit(dark))
        .key("mission-one-time-notes");

    let pb_owner = owner.clone();
    let pb_tpl = draft.template;
    let pb_mode = draft.task_mode;
    let pb_chip = mtheme::playbook_chip(
        template_label(draft.template),
        t("missions.control.template"),
        move |state: &mut S, tx| {
            if let Some(panel) = pb_owner.get(state).0 {
                panel.open_playbook(pb_tpl, pb_mode, "mission-editor-playbook");
                on_reader_open(state, tx);
                tx.focus("mission-reader-close", tx.focus_visible());
                tx.instant();
            }
        },
    )
    .key("mission-editor-playbook");

    let mut body = mtheme::editor_body()
        .child(briefs_view::choose_button(
            BriefEditor::Edit(draft.mission_id.clone()),
            locked || draft.conflict,
            owner.clone(),
        ))
        .child(text(&draft.title).text_role(TextRole::Body).wrap_anywhere())
        .child(mtheme::action_bar().child(pb_chip));

    if draft.loading_bodies {
        body = body.child(theme::note(t("missions.control.reader.loading"), "status"));
    } else if draft.load_failed {
        let msg_key = if draft.load_changed {
            "missions.control.reader.changed"
        } else {
            "missions.control.reader.unavailable"
        };
        body = body.child(mtheme::callout(t(msg_key), CalloutTone::Warning, "alert"));
    }

    body = body
        .child(mtheme::editor_field_label(t("missions.create.objective")))
        .child(objective_field)
        .child(mtheme::editor_field_label(t("missions.control.notes")))
        .child(notes_field);

    if let Some(err_key) = draft.validation_error {
        body = body.child(mtheme::callout(t(err_key), CalloutTone::Danger, "alert"));
    }
    if let Some(err_key) = ctrl.error {
        body = body.child(
            mtheme::callout(t(err_key), CalloutTone::Danger, "alert").key("mission-one-time-error"),
        );
    }
    if let Some(note_key) = ctrl.status_note {
        body = body.child(mtheme::callout(t(note_key), CalloutTone::Info, "status"));
    }

    let mut footer = layout::action_row().child(briefs_view::save_button(
        BriefEditor::Edit(draft.mission_id.clone()),
        locked || draft.conflict || draft.objective.text.trim().is_empty(),
        owner.clone(),
    ));
    if (draft.load_failed || draft.conflict) && !draft.loading_bodies {
        let retry_owner = owner.clone();
        footer = footer.child(
            theme::button(
                t("missionsPanel.reader.retry"),
                Flat,
                busy,
                move |state: &mut S, tx| {
                    if let Some(panel) = retry_owner.get(state).0 {
                        panel.reload_edit_mission();
                        tx.instant();
                    }
                },
            )
            .key("mission-one-time-edit-retry"),
        );
    }
    let submit_owner = owner.clone();
    let cancel_owner = owner;
    footer = footer
        .child(
            theme::button(
                t("missions.control.save"),
                Submit,
                locked || draft.conflict || draft.objective.text.trim().is_empty(),
                move |state: &mut S, tx| {
                    if let Some(panel) = submit_owner.get(state).0 {
                        panel.submit_one_time();
                        tx.instant();
                    }
                },
            )
            .key("mission-one-time-submit"),
        )
        .child(
            theme::button(
                t("missions.control.cancel"),
                Flat,
                busy,
                move |state: &mut S, tx| {
                    if let Some(panel) = cancel_owner.get(state).0 {
                        panel.one_time.close();
                        panel.briefs.close();
                        tx.instant();
                    }
                },
            )
            .key("mission-one-time-cancel"),
        );

    mtheme::editor_card(t("missions.control.edit"), close_btn)
        .key("mission-one-time-editor")
        .role("region")
        .label(t("missions.control.edit"))
        .child(body.child(footer))
}

fn delete_view<S: 'static>(ui: &Panel, draft: &DeleteDraft, owner: Scoped<S>) -> El {
    let ctrl = &ui.one_time;
    let busy = ctrl.busy;
    let waiting_prefs = ctrl.prefs_loading && !draft.attempted;
    let checkbox_locked = busy || draft.attempted || waiting_prefs;
    let delete_label = t("missions.preferences.deleteSessions");

    let check_owner = owner.clone();
    let checkbox = chrome::checkbox_cell(
        delete_label.into(),
        draft.delete_managed_sessions,
        checkbox_locked,
        move |state: &mut S| {
            if let Some(panel) = check_owner.get(state).0
                && let Some(Mode::Delete(d)) = &mut panel.one_time.mode
                && !d.attempted
                && !panel.one_time.prefs_loading
            {
                d.delete_managed_sessions = !d.delete_managed_sessions;
            }
        },
    )
    .key("mission-delete-sessions-checkbox");

    let mut card = mtheme::delete_confirm_card(t("missions.control.delete"), &draft.title)
        .key("mission-delete-dialog")
        .role("alertdialog")
        .label(t("missions.control.delete"))
        .child(chrome::setting_row_with_info(delete_label, None, checkbox))
        .child(
            text(t("missions.cleanup.preserved"))
                .text_role(TextRole::Small)
                .wrap_anywhere(),
        );

    if waiting_prefs {
        card = card.child(theme::note(t("missions.control.form.loading"), "status"));
    }
    if let Some(err_key) = ctrl.error {
        card = card.child(
            mtheme::callout(t(err_key), CalloutTone::Danger, "alert").key("mission-delete-error"),
        );
    }
    if let Some(note_key) = ctrl.status_note {
        card = card.child(mtheme::callout(t(note_key), CalloutTone::Info, "status"));
    }

    let confirm_owner = owner.clone();
    let cancel_owner = owner;
    card.child(
        layout::action_row()
            .child(
                mtheme::action_button(
                    &mtheme::TRASH,
                    t("missions.control.delete"),
                    ActionTone::Danger,
                    busy || waiting_prefs,
                    false,
                    move |state: &mut S, tx| {
                        if let Some(panel) = confirm_owner.get(state).0 {
                            panel.submit_one_time();
                            tx.instant();
                        }
                    },
                )
                .key("mission-delete-confirm"),
            )
            .child(
                theme::button(
                    t("missions.control.cancel"),
                    Flat,
                    busy,
                    move |state: &mut S, tx| {
                        if let Some(panel) = cancel_owner.get(state).0 {
                            panel.one_time.close();
                            tx.instant();
                        }
                    },
                )
                .key("mission-delete-cancel"),
            ),
    )
}

fn template_description_key(template: Template) -> &'static str {
    match template {
        Template::Custom => "missions.control.template.custom.description",
        Template::Debug => "missions.control.template.debug.description",
        Template::Wayfinder => "missions.control.template.wayfinder.description",
        Template::Delivery => "missions.control.template.delivery.description",
        Template::Compare => "missions.control.template.compare.description",
    }
}

fn cycle_optional(choices: &[String], current: Option<&str>) -> Option<String> {
    if choices.is_empty() {
        return None;
    }
    match current.and_then(|c| choices.iter().position(|item| item == c)) {
        None => Some(choices[0].clone()),
        Some(idx) if idx + 1 < choices.len() => Some(choices[idx + 1].clone()),
        Some(_) => None,
    }
}

fn cycle_model(
    choices: &[MissionModelRef],
    current: Option<&MissionModelRef>,
) -> Option<MissionModelRef> {
    if choices.is_empty() {
        return None;
    }
    match current.and_then(|c| {
        choices
            .iter()
            .position(|item| item.provider_id == c.provider_id && item.id == c.id)
    }) {
        None => Some(choices[0].clone()),
        Some(idx) if idx + 1 < choices.len() => Some(choices[idx + 1].clone()),
        Some(_) => None,
    }
}
