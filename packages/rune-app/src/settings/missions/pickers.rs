//! Role labels and native agent/model/variant pickers for Mission execution profiles.
use super::Picker;
use crate::strings::t;
use codenomad_client::settings::missions::{
    MissionExecution, MissionModelRef, ProfileAgent, ProfileModel,
};
use rune::El;
use rune_theme_codenomad::settings as chrome;
use std::collections::BTreeMap;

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

pub(crate) fn prepare_model_picker_options(
    current_model: Option<&MissionModelRef>,
    selected_model: Option<&ProfileModel>,
    shown_models: &[&ProfileModel],
    known_names: Option<&BTreeMap<(String, String), String>>,
    default_label: &str,
    unavailable_label: &str,
) -> PickerOptions<MissionModelRef> {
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
    let mut counts: BTreeMap<(&str, &str), usize> = BTreeMap::new();
    for m in &models {
        *counts
            .entry((m.provider_name.as_str(), m.name.as_str()))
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
            .get(&(m.provider_name.as_str(), m.name.as_str()))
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

#[allow(clippy::too_many_arguments)]
pub(super) fn build_model_picker<S: 'static>(
    index: usize,
    title: &str,
    role: &'static str,
    selected: Option<&MissionExecution>,
    selected_model: Option<&ProfileModel>,
    shown_models: &[&ProfileModel],
    known_names: &BTreeMap<(String, String), String>,
    disabled: bool,
    open_picker: Option<Picker>,
    layers: &mut Vec<El>,
    set_picker: impl Fn(&mut S, Option<Picker>) + Copy + 'static,
    change_role: impl Fn(&mut S, &'static str, Option<MissionExecution>) + Clone + 'static,
) -> El {
    let native = if role == "comparator" {
        role_label("coordinator")
    } else {
        t("missions.control.execution.nativeDefault")
    };
    let options = prepare_model_picker_options(
        selected.and_then(|e| e.model.as_ref()),
        selected_model,
        shown_models,
        Some(known_names),
        native,
        t("missions.control.profiles.unavailable"),
    );
    let aria = format!("{title} · {}", t("missions.control.execution.model"));
    let base = selected.cloned().unwrap_or_default();
    settings_role_picker(
        &format!("mission-model-{role}"),
        &aria,
        options,
        Picker::RoleModel(index),
        open_picker,
        disabled,
        layers,
        set_picker,
        move |s, chosen| {
            let unchanged = match (&base.model, &chosen) {
                (Some(cur), Some(next)) => cur.provider_id == next.provider_id && cur.id == next.id,
                (None, None) => true,
                _ => false,
            };
            if !unchanged {
                let mut next = base.clone();
                // Switching models clears any incompatible variant.
                next.model = chosen;
                change_role(s, role, Some(next));
            }
        },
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
