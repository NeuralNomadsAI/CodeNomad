use crate::{
    missions::{
        directory::Panel,
        one_time::{CreateDraft, CreatePicker, EditDraft},
        task_rows::role_label,
        view::Scoped,
    },
    settings::missions::{preferred_models, push_unique_label},
    strings::t,
};
use codenomad_client::settings::missions::{
    MissionModelRef, MissionTaskMode, ProfileModel, legal_profile_agents,
};
use rune::El;
use rune_theme_codenomad::{
    button::Button,
    feedback, layout,
    missions::{self as mtheme, CalloutTone},
    settings as chrome,
};
use std::collections::BTreeMap;

pub(super) fn coordinator_picker<S: 'static>(
    choice: &crate::missions::calendars::CoordinatorChoice,
    edit: Option<&EditDraft>,
    locked: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let label = t("missions.scheduling.coordinatorMode");
    let locked = locked || edit.is_some();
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
            existing == (choice.existing || edit.is_some()),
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
    if let Some(edit) = edit {
        return group.child(chrome::build_stacked_picker(
            chrome::full_picker(
                "mission-calendar-coordinator",
                t("missions.scheduling.coordinatorSelect"),
                &[],
            )
            .current(Some(&edit.coordinator))
            .disabled(true),
            layers,
        ));
    }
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
    let picker = chrome::full_picker(
        "mission-calendar-coordinator",
        t("missions.scheduling.coordinatorSelect"),
        &options,
    )
    .current(current.as_deref())
    .open(is_open)
    .disabled(locked || choice.rows.is_empty())
    .on_toggle(move |state: &mut S| {
        if let Some(panel) = toggle_owner.get(state).0 {
            if !is_open && let Some(d) = panel.one_time.form_mut() {
                d.open_picker = None;
                if let Some(calendar) = d.calendar.as_deref_mut() {
                    calendar.schedule.open_picker = None;
                }
            }
            if let Some(choice) = panel.coordinator_choice() {
                choice.picker_open = !is_open;
            }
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
        group = group.child(feedback::status_note(t("missions.control.form.loading")));
    } else if choice.failed || choice.has_more() || choice.rows.is_empty() {
        let label = if choice.failed {
            "missionsPanel.reader.retry"
        } else if choice.has_more() {
            "missions.scheduling.moreSources"
        } else {
            "missions.control.refresh"
        };
        group = group.child(
            layout::action_row().child(
                Button::secondary(t(label))
                    .disabled(locked)
                    .on_press_tx(move |state, tx| {
                        if let Some(panel) = owner.get(state).0 {
                            panel.load_calendar_coordinators();
                            tx.instant();
                        }
                    })
                    .build(),
            ),
        );
    }
    group
}

pub(super) fn profiles_section<S: 'static>(
    ui: &Panel,
    draft: &CreateDraft,
    locked: bool,
    owner: Scoped<S>,
    model_prefs: (Option<&serde_json::Value>, Option<&serde_json::Value>),
    layers: &mut Vec<El>,
) -> El {
    let ctrl = &ui.one_time;
    let mut box_el = mtheme::inset_box().key("mission-one-time-profiles");
    if ctrl.catalog_loading {
        return box_el.child(feedback::status_note(t("missions.control.form.loading")));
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
                    Button::secondary(t("missionsPanel.reader.retry"))
                        .on_press_tx(move |state: &mut S, tx| {
                            if let Some(panel) = retry_owner.get(state).0 {
                                panel.ensure_one_time_catalog();
                                tx.instant();
                            }
                        })
                        .key("mission-one-time-catalog-retry")
                        .build(),
                ),
            );
    }

    let settings_mode = MissionTaskMode::Native;
    let default_label = t("missions.control.execution.nativeDefault");
    let unavailable_label = t("missions.control.profiles.unavailable");
    let catalog_models: &[ProfileModel] = ctrl
        .catalog
        .as_ref()
        .map(|cat| cat.models.as_slice())
        .unwrap_or(&[]);
    let shown_models = preferred_models(catalog_models, model_prefs.0, model_prefs.1);

    for role in std::iter::once("coordinator").chain(draft.template.allowed_roles().iter().copied())
    {
        let current = draft.execution_for(role);
        let role_name = role_label(role);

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

        let current_agent = current.as_ref().and_then(|e| e.agent.as_deref());
        let agent_picker = role_agent_picker(
            role,
            &role_name,
            current_agent,
            &legal_agents,
            default_label,
            unavailable_label,
            locked || (legal_agents.is_empty() && current_agent.is_none()),
            draft.open_picker.as_ref() == Some(&CreatePicker::RoleAgent(role.to_owned())),
            owner.clone(),
            layers,
        );

        let selected_model_ref = current.as_ref().and_then(|e| e.model.as_ref());
        let selected_model = selected_model_ref.and_then(|saved| {
            catalog_models
                .iter()
                .find(|m| m.provider_id == saved.provider_id && m.id == saved.id)
        });
        let model_picker = role_model_picker(
            role,
            &role_name,
            selected_model_ref,
            selected_model,
            &shown_models,
            ctrl.catalog.as_ref().map(|cat| &cat.all_model_names),
            if role == "comparator" {
                t("missions.control.profiles.role.coordinator")
            } else {
                default_label
            },
            unavailable_label,
            locked || (catalog_models.is_empty() && selected_model_ref.is_none()),
            draft.open_picker.as_ref() == Some(&CreatePicker::RoleModel(role.to_owned())),
            owner.clone(),
            layers,
        );

        box_el = box_el
            .child(mtheme::editor_field_label(&role_name))
            .child(mtheme::editor_field_label(t(
                "missions.control.execution.agent",
            )))
            .child(agent_picker)
            .child(mtheme::editor_field_label(t(
                "missions.control.execution.model",
            )))
            .child(model_picker);

        let has_variants = selected_model.is_some_and(|m| !m.variants.is_empty())
            || selected_model_ref.is_some_and(|m| m.variant.is_some());
        if selected_model_ref.is_some() && has_variants {
            let variant_picker = role_variant_picker(
                role,
                &role_name,
                selected_model_ref.and_then(|m| m.variant.as_deref()),
                selected_model.map(|m| m.variants.as_slice()).unwrap_or(&[]),
                default_label,
                unavailable_label,
                locked,
                draft.open_picker.as_ref() == Some(&CreatePicker::RoleVariant(role.to_owned())),
                owner.clone(),
                layers,
            );
            box_el = box_el
                .child(mtheme::editor_field_label(t(
                    "missions.control.execution.variant",
                )))
                .child(variant_picker);
        }
    }
    box_el
}

#[allow(clippy::too_many_arguments)]
fn role_agent_picker<S: 'static>(
    role: &str,
    role_name: &str,
    current_agent: Option<&str>,
    legal_agents: &[String],
    default_label: &str,
    unavailable_label: &str,
    disabled: bool,
    open: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let mut labels = vec![default_label.to_owned()];
    let mut values: Vec<Option<String>> = vec![None];
    if let Some(saved) = current_agent
        && !legal_agents.iter().any(|id| id == saved)
    {
        push_unique_label(&mut labels, format!("{saved} · {unavailable_label}"), saved);
        values.push(Some(saved.to_owned()));
    }
    for agent_id in legal_agents {
        let candidate = if agent_id == default_label || labels.contains(agent_id) {
            format!("{agent_id} · {}", t("missions.control.execution.agent"))
        } else {
            agent_id.clone()
        };
        push_unique_label(&mut labels, candidate, agent_id);
        values.push(Some(agent_id.clone()));
    }
    let current_index = current_agent
        .and_then(|saved| values.iter().position(|v| v.as_deref() == Some(saved)))
        .unwrap_or(0);
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let picker_id = CreatePicker::RoleAgent(role.to_owned());
    let is_open = open && !disabled;
    let aria = format!("{role_name} · {}", t("missions.control.execution.agent"));
    let toggle_owner = owner.clone();
    let close_owner = owner.clone();
    let choose_owner = owner;
    let role_owned = role.to_owned();
    let labels_for_choose = labels.clone();
    let control = chrome::full_picker(&format!("mission-one-time-agent-{role}"), &aria, &refs)
        .current(Some(refs[current_index]))
        .disabled(disabled)
        .open(is_open)
        .on_toggle(move |state: &mut S| {
            if let Some(panel) = toggle_owner.get(state).0
                && let Some(d) = panel.one_time.form_mut()
            {
                d.set_open_picker((!is_open).then(|| picker_id.clone()));
            }
        })
        .on_close(move |state: &mut S| {
            if let Some(panel) = close_owner.get(state).0
                && let Some(d) = panel.one_time.form_mut()
            {
                d.set_open_picker(None);
            }
        })
        .on_choose(move |state: &mut S, value, _| {
            if let Some(panel) = choose_owner.get(state).0
                && let Some(d) = panel.one_time.form_mut()
            {
                d.set_open_picker(None);
                if let Some(pos) = labels_for_choose.iter().position(|label| label == value) {
                    let chosen = values[pos].clone();
                    let current = d.execution_for(&role_owned).and_then(|e| e.agent);
                    if chosen != current {
                        d.set_role_agent(&role_owned, chosen);
                    }
                }
            }
        });
    chrome::build_picker(control, layers)
}

#[allow(clippy::too_many_arguments)]
fn role_model_picker<S: 'static>(
    role: &str,
    role_name: &str,
    current_model: Option<&MissionModelRef>,
    selected_model: Option<&ProfileModel>,
    shown_models: &[&ProfileModel],
    known_names: Option<&BTreeMap<(String, String), String>>,
    default_label: &str,
    unavailable_label: &str,
    disabled: bool,
    open: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let mut models: Vec<&ProfileModel> = shown_models.to_vec();
    if let Some(saved) = selected_model
        && !models
            .iter()
            .any(|m| m.provider_id == saved.provider_id && m.id == saved.id)
    {
        models.push(saved);
        models.sort_by(|l, r| {
            l.provider_id
                .to_lowercase()
                .cmp(&r.provider_id.to_lowercase())
                .then_with(|| l.name.to_lowercase().cmp(&r.name.to_lowercase()))
                .then_with(|| l.id.to_lowercase().cmp(&r.id.to_lowercase()))
        });
    }
    let mut counts: BTreeMap<(String, String), usize> = BTreeMap::new();
    for m in &models {
        *counts
            .entry((m.provider_name.clone(), m.name.clone()))
            .or_default() += 1;
    }
    let mut labels = vec![default_label.to_owned()];
    let mut values: Vec<Option<MissionModelRef>> = vec![None];
    if let Some(saved) = current_model
        && selected_model.is_none()
    {
        let display = known_names
            .and_then(|map| map.get(&(saved.provider_id.clone(), saved.id.clone())))
            .cloned()
            .unwrap_or_else(|| format!("{}/{}", saved.provider_id, saved.id));
        push_unique_label(
            &mut labels,
            format!("{display} · {unavailable_label}"),
            &format!("{}/{}", saved.provider_id, saved.id),
        );
        values.push(Some(saved.clone()));
    }
    for m in &models {
        let base_label = format!("{} · {}", m.provider_name, m.name);
        let duplicate = counts
            .get(&(m.provider_name.clone(), m.name.clone()))
            .copied()
            .unwrap_or(0)
            > 1;
        let disambiguator = format!("{}/{}", m.provider_id, m.id);
        let candidate = if duplicate || base_label == default_label || labels.contains(&base_label)
        {
            format!("{base_label} ({disambiguator})")
        } else {
            base_label
        };
        push_unique_label(&mut labels, candidate, &disambiguator);
        values.push(Some(MissionModelRef {
            provider_id: m.provider_id.clone(),
            id: m.id.clone(),
            variant: None,
        }));
    }
    let current_index = current_model
        .and_then(|saved| {
            values.iter().position(|v| {
                v.as_ref()
                    .is_some_and(|m| m.provider_id == saved.provider_id && m.id == saved.id)
            })
        })
        .unwrap_or(0);
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let picker_id = CreatePicker::RoleModel(role.to_owned());
    let is_open = open && !disabled;
    let aria = format!("{role_name} · {}", t("missions.control.execution.model"));
    let toggle_owner = owner.clone();
    let close_owner = owner.clone();
    let choose_owner = owner;
    let role_owned = role.to_owned();
    let labels_for_choose = labels.clone();
    let control = chrome::full_picker(&format!("mission-one-time-model-{role}"), &aria, &refs)
        .current(Some(refs[current_index]))
        .disabled(disabled)
        .open(is_open)
        .on_toggle(move |state: &mut S| {
            if let Some(panel) = toggle_owner.get(state).0
                && let Some(d) = panel.one_time.form_mut()
            {
                d.set_open_picker((!is_open).then(|| picker_id.clone()));
            }
        })
        .on_close(move |state: &mut S| {
            if let Some(panel) = close_owner.get(state).0
                && let Some(d) = panel.one_time.form_mut()
            {
                d.set_open_picker(None);
            }
        })
        .on_choose(move |state: &mut S, value, _| {
            if let Some(panel) = choose_owner.get(state).0
                && let Some(d) = panel.one_time.form_mut()
            {
                d.set_open_picker(None);
                if let Some(pos) = labels_for_choose.iter().position(|label| label == value) {
                    let chosen = values[pos].clone();
                    let current = d.execution_for(&role_owned).and_then(|e| e.model);
                    let unchanged = match (&current, &chosen) {
                        (Some(cur), Some(next)) => {
                            cur.provider_id == next.provider_id && cur.id == next.id
                        }
                        (None, None) => true,
                        _ => false,
                    };
                    if !unchanged {
                        d.set_role_model(&role_owned, chosen);
                    }
                }
            }
        });
    chrome::build_picker(control, layers)
}

#[allow(clippy::too_many_arguments)]
fn role_variant_picker<S: 'static>(
    role: &str,
    role_name: &str,
    current_variant: Option<&str>,
    available: &[String],
    default_label: &str,
    unavailable_label: &str,
    disabled: bool,
    open: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
) -> El {
    let mut labels = vec![default_label.to_owned()];
    let mut values: Vec<Option<String>> = vec![None];
    if let Some(saved) = current_variant
        && !available.iter().any(|v| v == saved)
    {
        push_unique_label(&mut labels, format!("{saved} · {unavailable_label}"), saved);
        values.push(Some(saved.to_owned()));
    }
    for variant in available {
        let candidate = if variant == default_label || labels.contains(variant) {
            format!("{variant} · {}", t("missions.control.execution.variant"))
        } else {
            variant.clone()
        };
        push_unique_label(&mut labels, candidate, variant);
        values.push(Some(variant.clone()));
    }
    let current_index = current_variant
        .and_then(|saved| values.iter().position(|v| v.as_deref() == Some(saved)))
        .unwrap_or(0);
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let picker_id = CreatePicker::RoleVariant(role.to_owned());
    let is_open = open && !disabled;
    let aria = format!("{role_name} · {}", t("missions.control.execution.variant"));
    let toggle_owner = owner.clone();
    let close_owner = owner.clone();
    let choose_owner = owner;
    let role_owned = role.to_owned();
    let labels_for_choose = labels.clone();
    let control = chrome::full_picker(&format!("mission-one-time-variant-{role}"), &aria, &refs)
        .current(Some(refs[current_index]))
        .disabled(disabled)
        .open(is_open)
        .on_toggle(move |state: &mut S| {
            if let Some(panel) = toggle_owner.get(state).0
                && let Some(d) = panel.one_time.form_mut()
            {
                d.set_open_picker((!is_open).then(|| picker_id.clone()));
            }
        })
        .on_close(move |state: &mut S| {
            if let Some(panel) = close_owner.get(state).0
                && let Some(d) = panel.one_time.form_mut()
            {
                d.set_open_picker(None);
            }
        })
        .on_choose(move |state: &mut S, value, _| {
            if let Some(panel) = choose_owner.get(state).0
                && let Some(d) = panel.one_time.form_mut()
            {
                d.set_open_picker(None);
                if let Some(pos) = labels_for_choose.iter().position(|label| label == value) {
                    let chosen = values[pos].clone();
                    let current = d
                        .execution_for(&role_owned)
                        .and_then(|e| e.model)
                        .and_then(|m| m.variant);
                    if chosen != current {
                        d.set_role_variant(&role_owned, chosen);
                    }
                }
            }
        });
    chrome::build_picker(control, layers)
}
