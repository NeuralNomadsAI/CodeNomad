//! Prompt-style agent/model/thinking pickers for Mission execution profile defaults.
use super::{Missions, Picker};
use crate::{
    model_picker::{
        Highlight, ModelPreferences, PickerState,
        mission::{self as model_field, Choices, Field, FieldView},
        mission_selectors::{
            self, AgentChoices, AgentField, AgentView, ThinkingChoices, ThinkingField, ThinkingView,
        },
    },
    strings::t,
};
use codenomad_client::settings::missions::{
    ExecutionChoice, FieldChoice, MissionDefaultScope, MissionModelId, MissionModelRef,
    MissionTemplate, ProfileAgent, ProfileModel,
};
use rune::{El, Tx, edit::TextEdit};
use rune_theme_codenomad::composer::model_picker::{ModelPickerFrame, ThinkingPickerFrame};
use std::{collections::BTreeMap, rc::Rc};

/// What the role pickers need from the window or panel showing Preferences → Missions.
pub(super) struct ModelLists<S> {
    pub access: fn(&mut S) -> Option<&mut Missions>,
    pub search: fn(&mut S) -> &mut TextEdit,
    pub open_providers: Option<fn(&mut S, &mut Tx)>,
    pub preferences: Rc<dyn ModelPreferences>,
}

struct RoleAgentField<S, C> {
    index: usize,
    role: &'static str,
    base: ExecutionChoice,
    access: fn(&mut S) -> Option<&mut Missions>,
    search: fn(&mut S) -> &mut TextEdit,
    change_role: C,
}

impl<S, C: Clone> Clone for RoleAgentField<S, C> {
    fn clone(&self) -> Self {
        Self {
            index: self.index,
            role: self.role,
            base: self.base.clone(),
            access: self.access,
            search: self.search,
            change_role: self.change_role.clone(),
        }
    }
}

impl<S, C> AgentField for RoleAgentField<S, C>
where
    S: 'static,
    C: Fn(&mut S, &'static str, ExecutionChoice) + Clone + 'static,
{
    type State = S;

    fn search<'a>(&self, state: &'a mut S) -> &'a mut TextEdit {
        (self.search)(state)
    }

    fn highlight<'a>(&self, state: &'a mut S) -> Option<Highlight<'a>> {
        let missions = (self.access)(state)?;
        (missions.open_picker == Some(Picker::RoleAgent(self.index)))
            .then(|| missions.model_picker.highlight())
    }

    fn set_open(&self, state: &mut S, open: bool) {
        if let Some(missions) = (self.access)(state) {
            missions.set_picker(open.then_some(Picker::RoleAgent(self.index)));
        }
    }

    fn choose(&self, state: &mut S, choice: FieldChoice<String>) {
        let mut next = self.base.clone();
        next.agent = choice;
        (self.change_role)(state, self.role, next);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_agent_picker<S: 'static>(
    index: usize,
    title: &str,
    scope: MissionDefaultScope,
    role: &'static str,
    own: &ExecutionChoice,
    available: &[&ProfileAgent],
    catalog_loaded: bool,
    disabled: bool,
    open: Option<&PickerState>,
    layers: &mut Vec<El>,
    lists: &ModelLists<S>,
    change_role: impl Fn(&mut S, &'static str, ExecutionChoice) + Clone + 'static,
) -> El {
    let inherit_label = scope.exception().map(|_| t("missions.depth.inherit"));
    mission_selectors::agent_view(
        RoleAgentField {
            index,
            role,
            base: own.clone(),
            access: lists.access,
            search: lists.search,
            change_role,
        },
        AgentView {
            key: &format!("mission-agent-{role}"),
            label: &format!("{title} · {}", t("missions.control.execution.agent")),
            fill: false,
            frame: &ModelPickerFrame::AGENT_MISSION_DEFAULTS,
            disabled,
            open,
        },
        AgentChoices {
            agents: available,
            current: &own.agent,
            inherit_label,
            empty_label: t("agentSelector.none"),
            catalog_loaded,
        },
        layers,
    )
}

struct RoleModelField<S, C> {
    index: usize,
    scope: MissionDefaultScope,
    role: &'static str,
    base: ExecutionChoice,
    effective_model: Option<MissionModelId>,
    inherited_variant: Option<String>,
    model_variants: Rc<BTreeMap<(String, String), Vec<String>>>,
    access: fn(&mut S) -> Option<&mut Missions>,
    search: fn(&mut S) -> &mut TextEdit,
    open_providers: Option<fn(&mut S, &mut Tx)>,
    change_role: C,
}

impl<S, C: Clone> Clone for RoleModelField<S, C> {
    fn clone(&self) -> Self {
        Self {
            index: self.index,
            scope: self.scope,
            role: self.role,
            base: self.base.clone(),
            effective_model: self.effective_model.clone(),
            inherited_variant: self.inherited_variant.clone(),
            model_variants: self.model_variants.clone(),
            access: self.access,
            search: self.search,
            open_providers: self.open_providers,
            change_role: self.change_role.clone(),
        }
    }
}

impl<S, C> Field for RoleModelField<S, C>
where
    S: 'static,
    C: Fn(&mut S, &'static str, ExecutionChoice) + Clone + 'static,
{
    type State = S;

    fn search<'a>(&self, state: &'a mut S) -> &'a mut TextEdit {
        (self.search)(state)
    }

    fn highlight<'a>(&self, state: &'a mut S) -> Option<Highlight<'a>> {
        let missions = (self.access)(state)?;
        (missions.open_picker == Some(Picker::RoleModel(self.index)))
            .then(|| missions.model_picker.highlight())
    }

    fn set_open(&self, state: &mut S, open: bool) {
        if let Some(missions) = (self.access)(state) {
            missions.set_picker(open.then_some(Picker::RoleModel(self.index)));
        }
    }

    fn choose(&self, state: &mut S, model: Option<MissionModelRef>) {
        let mut next = self.base.clone();
        match model {
            None => next.model = FieldChoice::Inherit,
            Some(chosen) => {
                let next_id = MissionModelId {
                    provider_id: chosen.provider_id,
                    id: chosen.id,
                };
                let same_as_effective = self.effective_model.as_ref() == Some(&next_id);
                next.model = FieldChoice::Value(next_id.clone());
                if !same_as_effective {
                    if self.scope.exception().is_none() {
                        next.variant = FieldChoice::Inherit;
                    } else if matches!(next.variant, FieldChoice::Value(_)) {
                        next.variant = FieldChoice::Default;
                    } else if next.variant.is_inherit()
                        && let Some(variant) = self.inherited_variant.as_deref()
                        && self
                            .model_variants
                            .get(&(next_id.provider_id, next_id.id))
                            .is_some_and(|list| !list.iter().any(|v| v == variant))
                    {
                        next.variant = FieldChoice::Default;
                    }
                }
            }
        }
        (self.change_role)(state, self.role, next);
    }

    fn open_providers(&self) -> Option<fn(&mut S, &mut Tx)> {
        self.open_providers
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_model_picker<S: 'static>(
    index: usize,
    title: &str,
    scope: MissionDefaultScope,
    role: &'static str,
    own: &ExecutionChoice,
    effective_model: Option<&MissionModelRef>,
    inherited_variant: Option<&str>,
    catalog_models: &[ProfileModel],
    known_names: &BTreeMap<(String, String), String>,
    disabled: bool,
    open: Option<&PickerState>,
    layers: &mut Vec<El>,
    lists: &ModelLists<S>,
    change_role: impl Fn(&mut S, &'static str, ExecutionChoice) + Clone + 'static,
) -> El {
    let is_scenario = scope.exception().is_some();
    let is_compare_arm = scope == MissionDefaultScope::Template(MissionTemplate::Compare)
        && matches!(role, "model-a" | "model-b");
    let top_choice = (is_scenario && !is_compare_arm).then(|| t("missions.depth.inherit"));
    let current_ref = own.model.as_value().map(|m| MissionModelRef {
        provider_id: m.provider_id.clone(),
        id: m.id.clone(),
        variant: None,
    });
    let effective_id = effective_model.map(|m| MissionModelId {
        provider_id: m.provider_id.clone(),
        id: m.id.clone(),
    });
    let model_variants = Rc::new(
        catalog_models
            .iter()
            .map(|m| ((m.provider_id.clone(), m.id.clone()), m.variants.clone()))
            .collect(),
    );
    model_field::view(
        RoleModelField {
            index,
            scope,
            role,
            base: own.clone(),
            effective_model: effective_id,
            inherited_variant: inherited_variant.map(str::to_owned),
            model_variants,
            access: lists.access,
            search: lists.search,
            open_providers: lists.open_providers,
            change_role,
        },
        FieldView {
            key: &format!("mission-model-{role}"),
            label: &format!("{title} · {}", t("missions.control.execution.model")),
            fill: false,
            frame: &ModelPickerFrame::MISSION_DEFAULTS,
            disabled,
            open,
            preferences: lists.preferences.clone(),
        },
        Choices {
            models: catalog_models,
            known_names: Some(known_names),
            current: current_ref.as_ref(),
            explicit_empty: own.model.is_default(),
            top_choice,
            empty_label: t("modelSelector.none"),
        },
        layers,
    )
}

struct RoleThinkingField<S, C> {
    index: usize,
    role: &'static str,
    base: ExecutionChoice,
    access: fn(&mut S) -> Option<&mut Missions>,
    change_role: C,
}

impl<S, C: Clone> Clone for RoleThinkingField<S, C> {
    fn clone(&self) -> Self {
        Self {
            index: self.index,
            role: self.role,
            base: self.base.clone(),
            access: self.access,
            change_role: self.change_role.clone(),
        }
    }
}

impl<S, C> ThinkingField for RoleThinkingField<S, C>
where
    S: 'static,
    C: Fn(&mut S, &'static str, ExecutionChoice) + Clone + 'static,
{
    type State = S;

    fn highlight<'a>(&self, state: &'a mut S) -> Option<Highlight<'a>> {
        let missions = (self.access)(state)?;
        (missions.open_picker == Some(Picker::RoleVariant(self.index)))
            .then(|| missions.model_picker.highlight())
    }

    fn set_open(&self, state: &mut S, open: bool) {
        if let Some(missions) = (self.access)(state) {
            missions.set_picker(open.then_some(Picker::RoleVariant(self.index)));
        }
    }

    fn choose(&self, state: &mut S, choice: FieldChoice<String>) {
        let mut next = self.base.clone();
        next.variant = choice;
        (self.change_role)(state, self.role, next);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_variant_picker<S: 'static>(
    index: usize,
    title: &str,
    scope: MissionDefaultScope,
    role: &'static str,
    own: &ExecutionChoice,
    effective_model: Option<&MissionModelRef>,
    selected_model: Option<&ProfileModel>,
    disabled: bool,
    open: Option<&PickerState>,
    layers: &mut Vec<El>,
    lists: &ModelLists<S>,
    change_role: impl Fn(&mut S, &'static str, ExecutionChoice) + Clone + 'static,
) -> El {
    let available: &[String] = selected_model.map(|m| m.variants.as_slice()).unwrap_or(&[]);
    let inherit_label = scope.exception().map(|_| t("missions.depth.inherit"));
    mission_selectors::thinking_view(
        RoleThinkingField {
            index,
            role,
            base: own.clone(),
            access: lists.access,
            change_role,
        },
        ThinkingView {
            key: &format!("mission-variant-{role}"),
            label: &format!("{title} · {}", t("missions.control.execution.variant")),
            fill: false,
            frame: &ThinkingPickerFrame::MISSION_DEFAULTS,
            disabled: disabled || (effective_model.is_none() && own.variant.is_inherit()),
            open,
        },
        ThinkingChoices {
            variants: available,
            current: &own.variant,
            inherit_label,
            default_label: t("thinkingSelector.variant.default"),
            model_catalogued: selected_model.is_some(),
        },
        layers,
    )
}
