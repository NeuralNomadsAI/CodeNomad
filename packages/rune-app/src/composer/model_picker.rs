//! Floating anchored model picker overlay with deduplicated base models grouped by provider.
use crate::{Phase, State, screen, strings::t};
use rune::{El, Key, KeyEvent, Tx, col};
use rune_theme_codenomad::{
    Space,
    composer::{self as theme_composer, model_picker},
    layout::Layout,
};

#[derive(Clone)]
struct BaseModel {
    provider_id: String,
    model_id: String,
    provider_label: String,
    name: String,
    reference: serde_json::Value,
    has_variant: bool,
}

fn ref_pair(reference: &serde_json::Value) -> Option<(&str, &str)> {
    let provider = reference.get("providerID")?.as_str()?;
    let id = reference.get("id")?.as_str()?;
    (!provider.is_empty() && !id.is_empty()).then_some((provider, id))
}

fn ref_variant(reference: &serde_json::Value) -> Option<&str> {
    reference
        .get("variant")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
}

fn split_provider_and_name(label: &str, provider_id: &str) -> (String, String) {
    let mut parts = label.split(" · ");
    let first = parts.next().unwrap_or(label).trim();
    match parts.next().map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => (first.to_owned(), name.to_owned()),
        None => (provider_id.to_owned(), first.to_owned()),
    }
}

/// Deduplicates `agent.models` by `(providerID, id)`, preferring the base (variant-free) entry
/// so thinking levels never pollute the model picker as flat rows.
fn base_models(agent: &crate::agent::Ui) -> Vec<BaseModel> {
    let mut out: Vec<BaseModel> = Vec::new();
    for model in &agent.models {
        let (provider_id, model_id) = match ref_pair(&model.reference) {
            Some((p, id)) => (p.to_owned(), id.to_owned()),
            None => (String::new(), model.label.clone()),
        };
        let has_variant = ref_variant(&model.reference).is_some();
        let (provider_label, name) = split_provider_and_name(&model.label, &provider_id);
        if let Some(existing) = out
            .iter_mut()
            .find(|item| item.provider_id == provider_id && item.model_id == model_id)
        {
            if existing.has_variant && !has_variant {
                existing.provider_label = provider_label;
                existing.name = name;
                existing.reference = model.reference.clone();
                existing.has_variant = false;
            }
        } else {
            out.push(BaseModel {
                provider_id,
                model_id,
                provider_label,
                name,
                reference: model.reference.clone(),
                has_variant,
            });
        }
    }
    out
}

fn matches_query(model: &BaseModel, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    model.name.to_lowercase().contains(query)
        || model.provider_label.to_lowercase().contains(query)
        || model.provider_id.to_lowercase().contains(query)
        || model.model_id.to_lowercase().contains(query)
}

/// Resolves the concrete catalog reference when picking a base model, applying the remembered
/// per-model thinking selection from `Owner::State` (or falling back to the current variant
/// when state preferences are unavailable).
fn resolve_model_choice(
    s: &State,
    agent: &crate::agent::Ui,
    provider_id: &str,
    model_id: &str,
    fallback: &serde_json::Value,
) -> serde_json::Value {
    if !provider_id.is_empty() && !model_id.is_empty() {
        let desired = if crate::settings::state_loaded(s) {
            crate::settings::model_thinking_selection(s, provider_id, model_id)
        } else {
            agent
                .current
                .as_ref()
                .and_then(ref_variant)
                .map(str::to_owned)
        };
        if let Some(variant) = desired
            && let Some(matched) = agent.models.iter().find(|m| {
                ref_pair(&m.reference) == Some((provider_id, model_id))
                    && ref_variant(&m.reference) == Some(variant.as_str())
            })
        {
            return matched.reference.clone();
        }
    }
    fallback.clone()
}

fn close_picker(s: &mut State, focus_trigger: bool, focus_visible: bool, tx: &mut Tx) {
    if let Some(agent) = s.agent.as_mut() {
        agent.picker = false;
    }
    s.composer.model_picker_active = None;
    if focus_trigger {
        tx.focus("composer-model-selector", focus_visible);
    }
    tx.instant();
}

fn visible_choices(agent: &crate::agent::Ui) -> (Vec<BaseModel>, Vec<(String, Vec<BaseModel>)>) {
    let all = base_models(agent);
    let query = agent.search.text.trim().to_lowercase();
    let recents: Vec<BaseModel> = if query.is_empty() {
        let mut seen: Vec<(String, String)> = Vec::new();
        agent
            .recent_models
            .iter()
            .filter_map(|recent| {
                let (p, id) = ref_pair(recent)?;
                if seen.iter().any(|(ep, eid)| ep == p && eid == id) {
                    return None;
                }
                let found = all
                    .iter()
                    .find(|m| m.provider_id == p && m.model_id == id)?
                    .clone();
                seen.push((p.to_owned(), id.to_owned()));
                Some(found)
            })
            .collect()
    } else {
        Vec::new()
    };

    let mut groups: Vec<(String, Vec<BaseModel>)> = Vec::new();
    for model in all.into_iter().filter(|m| matches_query(m, &query)) {
        let heading = if model.provider_label.trim().is_empty() {
            t("settings.providers.models.title").to_owned()
        } else {
            model.provider_label.clone()
        };
        if let Some((_, items)) = groups.iter_mut().find(|(label, _)| label == &heading) {
            items.push(model);
        } else {
            groups.push((heading, vec![model]));
        }
    }
    (recents, groups)
}

fn flat_choices(recents: &[BaseModel], groups: &[(String, Vec<BaseModel>)]) -> Vec<BaseModel> {
    let mut flat = Vec::with_capacity(
        recents.len() + groups.iter().map(|(_, items)| items.len()).sum::<usize>(),
    );
    flat.extend(recents.iter().cloned());
    for (_, items) in groups {
        flat.extend(items.iter().cloned());
    }
    flat
}

fn choose_base(s: &mut State, choice: &BaseModel, focus_visible: bool, tx: &mut Tx) {
    let disabled =
        s.phase != Phase::Ready || s.agent.as_ref().is_none_or(|agent| agent.model_locked());
    if disabled {
        return;
    }
    let reference = s.agent.as_ref().map(|agent| {
        resolve_model_choice(
            s,
            agent,
            &choice.provider_id,
            &choice.model_id,
            &choice.reference,
        )
    });
    if let (Some(reference), Some(agent)) = (reference, s.agent.as_mut()) {
        agent.choose_model(reference);
        agent.picker = false;
    }
    s.composer.model_picker_active = None;
    tx.focus("composer-model-selector", focus_visible);
    tx.instant();
}

pub(super) fn overlay(s: &State, layer: &mut Vec<El>) {
    let Some(agent) = s.agent.as_ref().filter(|a| a.picker) else {
        return;
    };
    let scope = s.input_scope.clone();
    let disabled = agent.model_locked() || s.phase != Phase::Ready;
    let current_pair = agent.current.as_ref().and_then(ref_pair);
    let (recents, groups) = visible_choices(agent);
    let flat = flat_choices(&recents, &groups);
    let highlighted = (!flat.is_empty()).then(|| {
        s.composer
            .model_picker_active
            .map_or(0, |idx| idx.min(flat.len() - 1))
    });

    let mut list = col().key("model-items").full_width().separate(Space::Xxs);
    let mut flat_index = 0usize;

    let push_row =
        |list: El, item: &BaseModel, key_prefix: &str, show_provider_sub: bool, idx: usize| {
            let selected = current_pair
                == Some((item.provider_id.as_str(), item.model_id.as_str()))
                || (current_pair.is_none() && Some(&item.reference) == agent.current.as_ref());
            let is_highlighted = highlighted == Some(idx);
            let subtitle = show_provider_sub
                .then_some(item.provider_label.as_str())
                .filter(|p| !p.trim().is_empty());
            let choice = item.clone();
            let press_scope = scope.clone();
            let hover_scope = scope.clone();
            list.child(model_picker::model_picker_row(
                format!("{key_prefix}{}", item.reference),
                &item.name,
                subtitle,
                selected,
                is_highlighted,
                disabled,
                move |s: &mut State, tx| {
                    if !s.current_scope(&press_scope) {
                        return;
                    }
                    choose_base(s, &choice, false, tx);
                },
                move |s: &mut State, inside, tx| {
                    if inside && s.current_scope(&hover_scope) {
                        s.composer.model_picker_active = Some(idx);
                        tx.live_only();
                    }
                },
            ))
        };

    if !recents.is_empty() {
        list = list.child(
            theme_composer::model_section_heading(t("promptInput.overlay.history"))
                .key("model-recents-heading"),
        );
        for item in &recents {
            list = push_row(list, item, "model-recent-", true, flat_index);
            flat_index += 1;
        }
    }

    for (group_idx, (heading, items)) in groups.iter().enumerate() {
        list = list.child(
            theme_composer::model_section_heading(heading).key(format!("model-group-{group_idx}")),
        );
        for item in items {
            list = push_row(list, item, "model-", false, flat_index);
            flat_index += 1;
        }
    }

    if flat.is_empty() {
        list = list.child(model_picker::model_picker_empty(t("unifiedPicker.empty")));
    }

    let list = crate::chat::reading::track_other_scroller_hover(
        list,
        crate::chat::reading::HOVER_MODEL_LIST,
    );

    let key_scope = scope.clone();
    let dismiss_scope = scope.clone();
    let key_choices = flat;
    let on_key_preview = move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
        if !s.current_scope(&key_scope) {
            return false;
        }
        if event.key == Key::Tab
            && !(event.mods.alt || event.mods.ctrl || event.mods.cmd || event.mods.logo)
        {
            close_picker(s, false, false, tx);
            return false;
        }
        if event.mods != rune::Mods::default() {
            return false;
        }
        match event.key {
            Key::Escape => {
                if !tx.key_repeat() {
                    close_picker(s, true, true, tx);
                }
                true
            }
            Key::Down if !key_choices.is_empty() => {
                let next = s
                    .composer
                    .model_picker_active
                    .map_or(0, |cur| (cur + 1) % key_choices.len());
                s.composer.model_picker_active = Some(next);
                true
            }
            Key::Up if !key_choices.is_empty() => {
                let len = key_choices.len();
                let next = s
                    .composer
                    .model_picker_active
                    .map_or(len - 1, |cur| (cur + len - 1) % len);
                s.composer.model_picker_active = Some(next);
                true
            }
            Key::Home if !key_choices.is_empty() && !tx.focus_within("model-search") => {
                s.composer.model_picker_active = Some(0);
                true
            }
            Key::End if !key_choices.is_empty() && !tx.focus_within("model-search") => {
                s.composer.model_picker_active = Some(key_choices.len() - 1);
                true
            }
            Key::Text(_) | Key::Backspace | Key::Delete if tx.focus_within("model-search") => {
                s.composer.model_picker_active = Some(0);
                false
            }
            Key::Enter => {
                if !tx.key_repeat() && !key_choices.is_empty() {
                    let idx = s
                        .composer
                        .model_picker_active
                        .map_or(0, |cur| cur.min(key_choices.len() - 1));
                    if let Some(choice) = key_choices.get(idx) {
                        choose_base(s, choice, true, tx);
                    }
                }
                true
            }
            _ => false,
        }
    };

    model_picker::model_picker_popover(
        "composer-model-selector",
        t("settings.providers.models.title"),
        &agent.search,
        t("modelSelector.placeholder.search"),
        screen::edit(&scope, screen::Editor::Model),
        on_key_preview,
        move |s: &mut State, tx| {
            if s.current_scope(&dismiss_scope) {
                close_picker(s, false, false, tx);
            }
        },
        list,
        layer,
    );
}
