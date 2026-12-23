//! Role labels and native agent/model/variant pickers for Mission execution profiles.
use super::{Missions, Picker};
use crate::{
    model_picker::{
        Highlight, ModelPreferences, PickerState,
        mission::{self as model_field, Choices, Field, FieldView},
    },
    strings::t,
};
use codenomad_client::settings::missions::{
    MissionExecution, MissionModelRef, ProfileAgent, ProfileModel,
};
use rune::{El, Tx, edit::TextEdit};
use rune_theme_codenomad::{composer::model_picker::ModelPickerFrame, settings as chrome};
use std::{collections::BTreeMap, rc::Rc};

pub(super) fn role_label(role: &str) -> &'static str {
    match role {
        "coordinator" => t("missions.control.profiles.role.coordinator"),
        "specialist" => t("missions.control.profiles.role.specialist"),
        "review-standards" => t("missions.control.profiles.role.review-standards"),
        "review-spec" => t("missions.control.profiles.role.review-spec"),
        "validator" => t("missions.control.profiles.role.validator"),
        "diagnostician" => t("missions.control.profiles.role.diagnostician"),
        "implementer" => t("missions.control.profiles.role.implementer"),
        "resolver" => t("missions.control.profiles.role.resolver"),
        "cartographer" => t("missions.control.profiles.role.cartographer"),
        "research" => t("missions.control.profiles.role.research"),
        "prototype" => t("missions.control.profiles.role.prototype"),
        "grilling" => t("missions.control.profiles.role.grilling"),
        "decision" => t("missions.control.profiles.role.decision"),
        "business-analyst" => t("missions.control.profiles.role.business-analyst"),
        "technical-architect" => t("missions.control.profiles.role.technical-architect"),
        "tech-lead" => t("missions.control.profiles.role.tech-lead"),
        "developer" => t("missions.control.profiles.role.developer"),
        "qa-engineer" => t("missions.control.profiles.role.qa-engineer"),
        "ui-ux-designer" => t("missions.control.profiles.role.ui-ux-designer"),
        "model-a" => t("missions.control.profiles.role.model-a"),
        "model-b" => t("missions.control.profiles.role.model-b"),
        "comparator" => t("missions.control.profiles.role.comparator"),
        _ => t("missions.control.profiles.role.specialist"),
    }
}

pub(super) fn push_unique_label(labels: &mut Vec<String>, candidate: String, disambiguator: &str) {
    if !labels.contains(&candidate) {
        labels.push(candidate);
        return;
    }
    let mut unique = format!("{candidate} ({disambiguator})");
    let mut suffix = 2usize;
    while labels.contains(&unique) {
        unique = format!("{candidate} ({disambiguator} #{suffix})");
        suffix += 1;
    }
    labels.push(unique);
}

pub(crate) struct PickerOptions<T> {
    pub(crate) labels: Vec<String>,
    pub(crate) values: Vec<Option<T>>,
    pub(crate) current_index: usize,
}

pub(crate) fn prepare_string_picker_options<'a>(
    current: Option<&str>,
    available: impl IntoIterator<Item = &'a str>,
    default_label: &str,
    unavailable_label: &str,
    collision_suffix: &str,
) -> PickerOptions<String> {
    let available: Vec<&str> = available.into_iter().collect();
    let mut labels = vec![default_label.to_owned()];
    let mut values: Vec<Option<String>> = vec![None];
    if let Some(saved) = current
        && !available.iter().any(|&item| item == saved)
    {
        push_unique_label(&mut labels, format!("{saved} · {unavailable_label}"), saved);
        values.push(Some(saved.to_owned()));
    }
    for item in available {
        let candidate = if item == default_label || labels.iter().any(|label| label == item) {
            format!("{item} · {collision_suffix}")
        } else {
            item.to_owned()
        };
        push_unique_label(&mut labels, candidate, item);
        values.push(Some(item.to_owned()));
    }
    let current_index = current
        .and_then(|saved| values.iter().position(|v| v.as_deref() == Some(saved)))
        .unwrap_or(0);
    PickerOptions {
        labels,
        values,
        current_index,
    }
}

#[allow(clippy::too_many_arguments)]
fn settings_role_picker<S: 'static, T: Clone + 'static>(
    key: &str,
    aria: &str,
    options: PickerOptions<T>,
    picker_id: Picker,
    open_picker: Option<Picker>,
    disabled: bool,
    layers: &mut Vec<El>,
    set_picker: impl Fn(&mut S, Option<Picker>) + Copy + 'static,
    on_choose: impl Fn(&mut S, Option<T>) + 'static,
) -> El {
    let refs: Vec<&str> = options.labels.iter().map(String::as_str).collect();
    let is_open = open_picker == Some(picker_id) && !disabled;
    let labels_for_choose = options.labels.clone();
    let values = options.values;
    let control = chrome::picker(key, aria, &refs)
        .current(Some(refs[options.current_index]))
        .disabled(disabled)
        .open(is_open)
        .on_toggle(move |s: &mut S| set_picker(s, (!is_open).then_some(picker_id)))
        .on_close(move |s: &mut S| set_picker(s, None))
        .on_choose(move |s: &mut S, value, _| {
            set_picker(s, None);
            if let Some(pos) = labels_for_choose.iter().position(|label| label == value) {
                on_choose(s, values[pos].clone());
            }
        });
    chrome::build_picker(control, layers)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_agent_picker<S: 'static>(
    index: usize,
    title: &str,
    role: &'static str,
    selected: Option<&MissionExecution>,
    available: &[&ProfileAgent],
    disabled: bool,
    open_picker: Option<Picker>,
    layers: &mut Vec<El>,
    set_picker: impl Fn(&mut S, Option<Picker>) + Copy + 'static,
    change_role: impl Fn(&mut S, &'static str, Option<MissionExecution>) + Clone + 'static,
) -> El {
    let options = prepare_string_picker_options(
        selected.and_then(|e| e.agent.as_deref()),
        available.iter().map(|a| a.id.as_str()),
        t("missions.control.execution.nativeDefault"),
        t("missions.control.profiles.unavailable"),
        t("missions.control.execution.agent"),
    );
    let aria = format!("{title} · {}", t("missions.control.execution.agent"));
    let base = selected.cloned().unwrap_or_default();
    settings_role_picker(
        &format!("mission-agent-{role}"),
        &aria,
        options,
        Picker::RoleAgent(index),
        open_picker,
        disabled,
        layers,
        set_picker,
        move |s, chosen| {
            if chosen != base.agent {
                let mut next = base.clone();
                next.agent = chosen;
                change_role(s, role, Some(next));
            }
        },
    )
}

/// What the role model lists need from the window or panel showing Preferences → Missions.
pub(super) struct ModelLists<S> {
    pub access: fn(&mut S) -> Option<&mut Missions>,
    pub search: fn(&mut S) -> &mut TextEdit,
    pub open_providers: Option<fn(&mut S, &mut Tx)>,
    pub preferences: Rc<dyn ModelPreferences>,
}

struct RoleModelField<S, C> {
    index: usize,
    role: &'static str,
    base: MissionExecution,
    access: fn(&mut S) -> Option<&mut Missions>,
    search: fn(&mut S) -> &mut TextEdit,
    open_providers: Option<fn(&mut S, &mut Tx)>,
    change_role: C,
}

impl<S, C: Clone> Clone for RoleModelField<S, C> {
    fn clone(&self) -> Self {
        Self {
            index: self.index,
            role: self.role,
            base: self.base.clone(),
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
    C: Fn(&mut S, &'static str, Option<MissionExecution>) + Clone + 'static,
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
        next.model = model;
        (self.change_role)(state, self.role, Some(next));
    }

    fn open_providers(&self) -> Option<fn(&mut S, &mut Tx)> {
        self.open_providers
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_model_picker<S: 'static>(
    index: usize,
    title: &str,
    role: &'static str,
    selected: Option<&MissionExecution>,
    catalog_models: &[ProfileModel],
    known_names: &BTreeMap<(String, String), String>,
    disabled: bool,
    open: Option<&PickerState>,
    layers: &mut Vec<El>,
    lists: &ModelLists<S>,
    change_role: impl Fn(&mut S, &'static str, Option<MissionExecution>) + Clone + 'static,
) -> El {
    model_field::view(
        RoleModelField {
            index,
            role,
            base: selected.cloned().unwrap_or_default(),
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
            current: selected.and_then(|e| e.model.as_ref()),
            default_label: if role == "comparator" {
                role_label("coordinator")
            } else {
                t("missions.control.execution.nativeDefault")
            },
        },
        layers,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_variant_picker<S: 'static>(
    index: usize,
    title: &str,
    role: &'static str,
    selected: Option<&MissionExecution>,
    selected_model: Option<&ProfileModel>,
    inherited_variant: Option<&str>,
    disabled: bool,
    open_picker: Option<Picker>,
    layers: &mut Vec<El>,
    set_picker: impl Fn(&mut S, Option<Picker>) + Copy + 'static,
    change_role: impl Fn(&mut S, &'static str, Option<MissionExecution>) + Clone + 'static,
) -> El {
    let native = inherited_variant.unwrap_or_else(|| t("missions.control.execution.nativeDefault"));
    let has_model = selected.and_then(|e| e.model.as_ref()).is_some();
    let control_disabled = disabled || !has_model;
    let available: &[String] = selected_model.map(|m| m.variants.as_slice()).unwrap_or(&[]);
    let options = prepare_string_picker_options(
        selected
            .and_then(|e| e.model.as_ref())
            .and_then(|m| m.variant.as_deref()),
        available.iter().map(String::as_str),
        native,
        t("missions.control.profiles.unavailable"),
        t("missions.control.execution.variant"),
    );
    let aria = format!("{title} · {}", t("missions.control.execution.variant"));
    let base = selected.cloned().unwrap_or_default();
    settings_role_picker(
        &format!("mission-variant-{role}"),
        &aria,
        options,
        Picker::RoleVariant(index),
        open_picker,
        control_disabled,
        layers,
        set_picker,
        move |s, chosen| {
            if let Some(mut model) = base.model.clone()
                && chosen != model.variant
            {
                model.variant = chosen;
                let mut next = base.clone();
                next.model = Some(model);
                change_role(s, role, Some(next));
            }
        },
    )
}
