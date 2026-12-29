//! Agents and models disclosure header and prompt-style role pickers for Mission Create/Edit.
use super::{ModelAccess, Scoped};
use crate::{
    missions::{
        directory::Panel,
        one_time::{
            CreateDraft, CreatePicker, EditDraft, OneTimeController, from_wire_exec,
            from_wire_profiles,
        },
    },
    model_picker::{
        Highlight,
        mission::{self as model_field, Choices, Field, FieldView},
        mission_selectors::{
            self, AgentChoices, AgentField, AgentView, ThinkingChoices, ThinkingField, ThinkingView,
        },
    },
    strings::{role_label, t},
};
use codenomad_client::settings::missions::{
    FieldChoice, MissionCatalog, MissionModelId, MissionModelRef, MissionProfiles, MissionTaskMode,
    ProfileModel, execution_label, legal_profile_agents, sanitize_profiles_with_catalog,
    summary_groups,
};
use rune::{El, Tx, edit::TextEdit};
use rune_theme_codenomad::{
    button::Button,
    composer::model_picker::{ModelPickerFrame, ThinkingPickerFrame},
    feedback, layout,
    missions::{self as mtheme, CalloutTone},
};

struct RoleAgentField<S> {
    role: String,
    owner: Scoped<S>,
}

impl<S> Clone for RoleAgentField<S> {
    fn clone(&self) -> Self {
        Self {
            role: self.role.clone(),
            owner: self.owner.clone(),
        }
    }
}

impl<S: 'static> AgentField for RoleAgentField<S> {
    type State = S;

    fn search<'a>(&self, state: &'a mut S) -> &'a mut TextEdit {
        let (panel, fallback) = self.owner.get(state);
        panel
            .and_then(|p| p.one_time.form_mut())
            .map_or(fallback, |d| &mut d.model_picker.search)
    }

    fn highlight<'a>(&self, state: &'a mut S) -> Option<Highlight<'a>> {
        let draft = self.owner.get(state).0?.one_time.form_mut()?;
        matches!(&draft.open_picker, Some(CreatePicker::RoleAgent(role)) if *role == self.role)
            .then(|| draft.model_picker.highlight())
    }

    fn set_open(&self, state: &mut S, open: bool) {
        if let Some(draft) = self.owner.get(state).0.and_then(|p| p.one_time.form_mut()) {
            draft.set_open_picker(open.then(|| CreatePicker::RoleAgent(self.role.clone())));
        }
    }

    fn choose(&self, state: &mut S, choice: FieldChoice<String>) {
        if let Some(panel) = self.owner.get(state).0 {
            let prefs = panel.one_time.prefs.clone();
            if let Some(draft) = panel.one_time.form_mut() {
                draft.set_role_agent_choice(&self.role, choice, &prefs);
            }
        }
    }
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
        if let Some(panel) = self.owner.get(state).0 {
            let prefs = panel.one_time.prefs.clone();
            let models = panel
                .one_time
                .catalog
                .as_ref()
                .map(|c| c.models.clone())
                .unwrap_or_default();
            if let Some(draft) = panel.one_time.form_mut() {
                let choice = model.map_or(FieldChoice::Inherit, |m| {
                    FieldChoice::Value(MissionModelId {
                        provider_id: m.provider_id,
                        id: m.id,
                    })
                });
                draft.set_role_model_choice(&self.role, choice, &prefs, &models);
            }
        }
    }

    fn open_providers(&self) -> Option<fn(&mut S, &mut Tx)> {
        Some(self.open_providers)
    }
}

struct RoleThinkingField<S> {
    role: String,
    owner: Scoped<S>,
}

impl<S> Clone for RoleThinkingField<S> {
    fn clone(&self) -> Self {
        Self {
            role: self.role.clone(),
            owner: self.owner.clone(),
        }
    }
}

impl<S: 'static> ThinkingField for RoleThinkingField<S> {
    type State = S;

    fn highlight<'a>(&self, state: &'a mut S) -> Option<Highlight<'a>> {
        let draft = self.owner.get(state).0?.one_time.form_mut()?;
        matches!(&draft.open_picker, Some(CreatePicker::RoleVariant(role)) if *role == self.role)
            .then(|| draft.model_picker.highlight())
    }

    fn set_open(&self, state: &mut S, open: bool) {
        if let Some(draft) = self.owner.get(state).0.and_then(|p| p.one_time.form_mut()) {
            draft.set_open_picker(open.then(|| CreatePicker::RoleVariant(self.role.clone())));
        }
    }

    fn choose(&self, state: &mut S, choice: FieldChoice<String>) {
        if let Some(panel) = self.owner.get(state).0 {
            let prefs = panel.one_time.prefs.clone();
            if let Some(draft) = panel.one_time.form_mut() {
                draft.set_role_variant_choice(&self.role, choice, &prefs);
            }
        }
    }
}

fn format_summary(
    profiles: Option<&MissionProfiles>,
    template: codenomad_client::missions::Template,
    catalog: Option<&MissionCatalog>,
) -> Option<String> {
    let sanitized = profiles.map(|p| match catalog {
        Some(cat) => sanitize_profiles_with_catalog(p.clone(), &cat.models),
        None => p.clone(),
    });
    let groups = summary_groups(sanitized.as_ref(), template);
    if groups.len() == 1 && groups[0].1.is_none() {
        return None;
    }
    let empty = t("modelSelector.none");
    let model_name = |m: &MissionModelRef| {
        catalog.and_then(|cat| {
            cat.models
                .iter()
                .find(|item| item.provider_id == m.provider_id && item.id == m.id)
                .map(|item| item.name.clone())
                .or_else(|| {
                    cat.all_model_names
                        .get(&(m.provider_id.clone(), m.id.clone()))
                        .cloned()
                })
        })
    };
    let parts: Vec<String> = groups
        .into_iter()
        .map(|(roles, exec)| {
            let role_names: Vec<_> = roles.into_iter().map(role_label).collect();
            let value =
                execution_label(exec.as_ref(), model_name).unwrap_or_else(|| empty.to_owned());
            format!("{}: {value}", role_names.join(", "))
        })
        .collect();
    Some(parts.join(" · "))
}

pub(super) fn header_label(
    ctrl: &OneTimeController,
    draft: &CreateDraft,
    edit: Option<&EditDraft>,
) -> String {
    let base = t("missions.create.agents");
    let next_text = format_summary(
        draft.profiles.as_ref(),
        draft.template,
        ctrl.catalog.as_ref(),
    );
    let Some(edit) = edit else {
        return next_text.map_or_else(|| base.to_owned(), |summary| format!("{base} · {summary}"));
    };
    let mut current = edit.initial_profiles.as_ref().map(from_wire_profiles);
    if edit.coordinator_dedicated && edit.live_coordinator_loaded {
        let live = edit
            .live_coordinator
            .as_ref()
            .map(from_wire_exec)
            .filter(|exec| !exec.is_empty());
        if let Some(profiles) = current.as_mut() {
            profiles.coordinator = live;
        } else if live.is_some() {
            current = Some(MissionProfiles {
                coordinator: live,
                roles: Default::default(),
            });
        }
    }
    let current_text = format_summary(
        current.as_ref(),
        edit.initial_template,
        ctrl.catalog.as_ref(),
    );
    if edit.form.uses_choices && (!ctrl.prefs_loaded || ctrl.prefs_loading) {
        return current_text
            .map_or_else(|| base.to_owned(), |summary| format!("{base} · {summary}"));
    }
    if current_text == next_text {
        return current_text
            .map_or_else(|| base.to_owned(), |summary| format!("{base} · {summary}"));
    }
    let none = t("modelSelector.none");
    format!(
        "{base} · {} → {}",
        current_text.as_deref().unwrap_or(none),
        next_text.as_deref().unwrap_or(none),
    )
}

pub(super) fn profiles_section<S: 'static>(
    ui: &Panel,
    draft: &CreateDraft,
    edit: Option<&EditDraft>,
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
    if let Some(edit) = edit {
        if edit.has_recorded_session && !edit.coordinator_dedicated {
            box_el = box_el.child(
                feedback::status_note(t("missions.control.profiles.sharedCoordinator"))
                    .key("mission-one-time-shared-coordinator"),
            );
        }
        if edit.coordinator_sync_pending {
            box_el = box_el.child(
                feedback::status_note(t("missions.control.profiles.syncPending"))
                    .key("mission-one-time-sync-pending"),
            );
        }
    }

    let can_freeze = !locked && draft.choices.has_inheriting_field(draft.template);
    let freeze_owner = owner.clone();
    box_el = box_el.child(
        layout::action_row().child(
            Button::secondary(t("missions.control.profiles.freeze"))
                .disabled(!can_freeze)
                .on_press_tx(move |state: &mut S, tx| {
                    if let Some(panel) = freeze_owner.get(state).0 {
                        let prefs = panel.one_time.prefs.clone();
                        let models = panel
                            .one_time
                            .catalog
                            .as_ref()
                            .map(|c| c.models.clone())
                            .unwrap_or_default();
                        if let Some(draft) = panel.one_time.form_mut() {
                            draft.freeze_choices(&prefs, &models);
                            tx.instant();
                        }
                    }
                })
                .key("mission-one-time-profiles-freeze")
                .build(),
        ),
    );

    let inherit_label = t("missions.depth.inherit");
    let catalog_loaded = ctrl.catalog.is_some();
    let catalog_agents = ctrl
        .catalog
        .as_ref()
        .map(|cat| cat.agents.as_slice())
        .unwrap_or(&[]);
    let catalog_models: &[ProfileModel] = ctrl
        .catalog
        .as_ref()
        .map(|cat| cat.models.as_slice())
        .unwrap_or(&[]);

    for role in std::iter::once("coordinator").chain(draft.template.allowed_roles().iter().copied())
    {
        let own = draft.choices.role_or_default(role);
        let effective = draft.execution_for(role);
        let role_name = role_label(role);
        let available_agents = legal_profile_agents(
            catalog_agents,
            role == "coordinator",
            MissionTaskMode::Native,
        );
        let agent_open =
            draft.open_picker.as_ref() == Some(&CreatePicker::RoleAgent(role.to_owned()));
        let agent_picker = mission_selectors::agent_view(
            RoleAgentField {
                role: role.to_owned(),
                owner: owner.clone(),
            },
            AgentView {
                key: &format!("mission-one-time-agent-{role}"),
                label: &format!("{role_name} · {}", t("missions.control.execution.agent")),
                fill: true,
                frame: &ModelPickerFrame::AGENT_MISSION_FORM,
                disabled: locked || (available_agents.is_empty() && own.agent.is_inherit()),
                open: agent_open.then_some(&draft.model_picker),
            },
            AgentChoices {
                agents: &available_agents,
                current: &own.agent,
                inherit_label: Some(inherit_label),
                empty_label: t("agentSelector.none"),
                catalog_loaded,
            },
            layers,
        );

        let selected_model_ref = own.model.as_value().map(|m| MissionModelRef {
            provider_id: m.provider_id.clone(),
            id: m.id.clone(),
            variant: None,
        });
        let effective_model_ref = effective.as_ref().and_then(|e| e.model.as_ref());
        let selected_model = effective_model_ref.and_then(|saved| {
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
                current: selected_model_ref.as_ref(),
                explicit_empty: own.model.is_default(),
                top_choice: Some(inherit_label),
                empty_label: t("modelSelector.none"),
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

        let available_variants: &[String] =
            selected_model.map(|m| m.variants.as_slice()).unwrap_or(&[]);
        let has_variants = !available_variants.is_empty()
            || matches!(own.variant, FieldChoice::Value(_))
            || effective_model_ref.is_some_and(|m| m.variant.is_some());
        if (effective_model_ref.is_some() && has_variants)
            || matches!(own.variant, FieldChoice::Value(_))
        {
            let variant_open =
                draft.open_picker.as_ref() == Some(&CreatePicker::RoleVariant(role.to_owned()));
            let variant_picker = mission_selectors::thinking_view(
                RoleThinkingField {
                    role: role.to_owned(),
                    owner: owner.clone(),
                },
                ThinkingView {
                    key: &format!("mission-one-time-variant-{role}"),
                    label: &format!("{role_name} · {}", t("missions.control.execution.variant")),
                    fill: true,
                    frame: &ThinkingPickerFrame::MISSION_FORM,
                    disabled: locked
                        || (effective_model_ref.is_none()
                            && !matches!(own.variant, FieldChoice::Value(_))),
                    open: variant_open.then_some(&draft.model_picker),
                },
                ThinkingChoices {
                    variants: available_variants,
                    current: &own.variant,
                    inherit_label: Some(inherit_label),
                    default_label: t("thinkingSelector.variant.default"),
                    model_catalogued: selected_model.is_some(),
                },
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
