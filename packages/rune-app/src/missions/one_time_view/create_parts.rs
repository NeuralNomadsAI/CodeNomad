use crate::{
    missions::{
        directory::Panel,
        one_time::{CreateDraft, CreatePicker, EditDraft},
        task_rows::role_label,
        view::Scoped,
    },
    model_picker::{
        Highlight,
        mission::{self as model_field, Choices, Field, FieldView},
    },
    settings::missions::prepare_string_picker_options,
    strings::t,
};
use codenomad_client::settings::missions::{
    MissionModelRef, MissionTaskMode, ProfileModel, legal_profile_agents,
};
use rune::{El, Tx, edit::TextEdit};
use rune_theme_codenomad::{
    button::Button,
    composer::model_picker::ModelPickerFrame,
    feedback, layout,
    missions::{self as mtheme, CalloutTone},
    settings as chrome,
};

/// What the role model lists need from the application around the Missions panel.
pub(crate) struct ModelAccess<S> {
    pub preferences: std::rc::Rc<dyn crate::model_picker::ModelPreferences>,
    pub open_providers: fn(&mut S, &mut Tx),
}

struct RoleModelField<S> {
    role: String,
    owner: Scoped<S>,
    open_providers: fn(&mut S, &mut Tx),
}

impl<S> Clone for RoleModelField<S> {
    fn clone(&self) -> Self {
        Self {
            role: self.role.clone(),
            owner: self.owner.clone(),
            open_providers: self.open_providers,
        }
    }
}

impl<S: 'static> Field for RoleModelField<S> {
    type State = S;

    fn search<'a>(&self, state: &'a mut S) -> &'a mut TextEdit {
        let (panel, fallback) = self.owner.get(state);
        panel
            .and_then(|p| p.one_time.form_mut())
            .map_or(fallback, |d| &mut d.model_picker.search)
    }

    fn highlight<'a>(&self, state: &'a mut S) -> Option<Highlight<'a>> {
        let draft = self.owner.get(state).0?.one_time.form_mut()?;
        matches!(&draft.open_picker, Some(CreatePicker::RoleModel(role)) if *role == self.role)
            .then(|| draft.model_picker.highlight())
    }

    fn set_open(&self, state: &mut S, open: bool) {
        if let Some(draft) = self.owner.get(state).0.and_then(|p| p.one_time.form_mut()) {
            draft.set_open_picker(open.then(|| CreatePicker::RoleModel(self.role.clone())));
        }
    }

    fn choose(&self, state: &mut S, model: Option<MissionModelRef>) {
        if let Some(draft) = self.owner.get(state).0.and_then(|p| p.one_time.form_mut()) {
            draft.set_role_model(&self.role, model);
        }
    }

    fn open_providers(&self) -> Option<fn(&mut S, &mut Tx)> {
        Some(self.open_providers)
    }
}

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
    models: &ModelAccess<S>,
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
        let model_open =
            draft.open_picker.as_ref() == Some(&CreatePicker::RoleModel(role.to_owned()));
        let model_picker = model_field::view(
            RoleModelField {
                role: role.to_owned(),
                owner: owner.clone(),
                open_providers: models.open_providers,
            },
            FieldView {
                key: &format!("mission-one-time-model-{role}"),
                label: &format!("{role_name} · {}", t("missions.control.execution.model")),
                fill: true,
                frame: &ModelPickerFrame::MISSION_FORM,
                disabled: locked || (catalog_models.is_empty() && selected_model_ref.is_none()),
                open: model_open.then_some(&draft.model_picker),
                preferences: models.preferences.clone(),
            },
            Choices {
                models: catalog_models,
                known_names: ctrl.catalog.as_ref().map(|cat| &cat.all_model_names),
                current: selected_model_ref,
                default_label: if role == "comparator" {
                    t("missions.control.profiles.role.coordinator")
                } else {
                    default_label
                },
            },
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
fn one_time_role_picker<S: 'static, T: Clone + 'static>(
    key: &str,
    aria: &str,
    labels: Vec<String>,
    values: Vec<T>,
    current_index: usize,
    picker_id: CreatePicker,
    disabled: bool,
    open: bool,
    owner: Scoped<S>,
    layers: &mut Vec<El>,
    apply: impl Fn(&mut CreateDraft, T) + 'static,
) -> El {
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    let is_open = open && !disabled;
    let toggle_owner = owner.clone();
    let close_owner = owner.clone();
    let choose_owner = owner;
    let control = chrome::full_picker(key, aria, &refs)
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
                if let Some(pos) = labels.iter().position(|label| label == value) {
                    apply(d, values[pos].clone());
                }
            }
        });
    chrome::build_picker(control, layers)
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
    let options = prepare_string_picker_options(
        current_agent,
        legal_agents.iter().map(String::as_str),
        default_label,
        unavailable_label,
        t("missions.control.execution.agent"),
    );
    let picker_id = CreatePicker::RoleAgent(role.to_owned());
    let aria = format!("{role_name} · {}", t("missions.control.execution.agent"));
    let role_owned = role.to_owned();
    one_time_role_picker(
        &format!("mission-one-time-agent-{role}"),
        &aria,
        options.labels,
        options.values,
        options.current_index,
        picker_id,
        disabled,
        open,
        owner,
        layers,
        move |d, chosen| {
            let current = d.execution_for(&role_owned).and_then(|e| e.agent);
            if chosen != current {
                d.set_role_agent(&role_owned, chosen);
            }
        },
    )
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
    let options = prepare_string_picker_options(
        current_variant,
        available.iter().map(String::as_str),
        default_label,
        unavailable_label,
        t("missions.control.execution.variant"),
    );
    let picker_id = CreatePicker::RoleVariant(role.to_owned());
    let aria = format!("{role_name} · {}", t("missions.control.execution.variant"));
    let role_owned = role.to_owned();
    one_time_role_picker(
        &format!("mission-one-time-variant-{role}"),
        &aria,
        options.labels,
        options.values,
        options.current_index,
        picker_id,
        disabled,
        open,
        owner,
        layers,
        move |d, chosen| {
            let current = d
                .execution_for(&role_owned)
                .and_then(|e| e.model)
                .and_then(|m| m.variant);
            if chosen != current {
                d.set_role_variant(&role_owned, chosen);
            }
        },
    )
}
