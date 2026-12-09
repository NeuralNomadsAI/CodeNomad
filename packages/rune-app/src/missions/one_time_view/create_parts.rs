use crate::{
    missions::{
        directory::Panel,
        one_time::{CreateDraft, Mode, to_settings_task_mode},
        task_rows::role_label,
        view::Scoped,
    },
    strings::t,
};
use codenomad_client::settings::missions::{MissionModelRef, legal_profile_agents};
use rune::El;
use rune_theme_codenomad::{
    git_panel::{self as theme, ButtonLook::Flat},
    layout,
    missions::{self as mtheme, CalloutTone},
    settings as chrome,
};

pub(super) fn coordinator_picker<S: 'static>(
    choice: &crate::missions::calendars::CoordinatorChoice,
    locked: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let label = t("missions.scheduling.coordinatorMode");
    let mut group = mtheme::column().child(mtheme::editor_field_label(label));
    let choices = [
        (false, "missions.scheduling.coordinatorNew"),
        (true, "missions.scheduling.coordinatorExisting"),
    ];
    let radio_owner = owner.clone();
    let actions = rune_theme_codenomad::selection_controls::RadioGroup::new(
        "mission-calendar-coordinator-mode",
        label,
    )
    .horizontal()
    .disabled(locked)
    .items(choices.into_iter().map(|(existing, key)| {
        rune_theme_codenomad::selection_controls::Radio::new(
            key,
            t(key),
            existing == choice.existing,
        )
        .key(key)
    }))
    .on_select_tx(move |state: &mut S, index, _, tx| {
        let Some((existing, _)) = choices.get(index).copied() else {
            return;
        };
        if let Some(panel) = radio_owner.get(state).0
            && let Some(choice) = panel.coordinator_choice()
        {
            let changed = choice.existing != existing;
            choice.use_existing(existing);
            if changed && existing && choice.rows.is_empty() {
                panel.load_calendar_coordinators();
            }
            tx.instant();
        }
    })
    .build();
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

pub(super) fn profiles_section<S: 'static>(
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

    let settings_mode = to_settings_task_mode(codenomad_client::missions::TaskMode::Native);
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
