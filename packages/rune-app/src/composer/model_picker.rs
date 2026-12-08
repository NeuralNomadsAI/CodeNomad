//! Floating anchored model picker overlay with deduplicated base models grouped by provider.
use crate::{Phase, State, screen, strings::t};
use rune::{El, Key, KeyEvent, Tx, col};
use rune_theme_codenomad::{Space, composer::model_picker, layout::Layout};

#[derive(Clone)]
struct BaseModel {
    provider_id: String,
    model_id: String,
    provider_label: String,
    name: String,
    reference: serde_json::Value,
    has_variant: bool,
    unavailable: bool,
}

pub(super) fn ref_pair(reference: &serde_json::Value) -> Option<(&str, &str)> {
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
        let (parsed_provider, name) = split_provider_and_name(&model.label, &provider_id);
        let provider_label = agent
            .provider_names
            .get(&provider_id)
            .cloned()
            .unwrap_or(parsed_provider);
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
                unavailable: false,
            });
        }
    }
    if let Some((reference, (provider_id, model_id))) = agent
        .current
        .as_ref()
        .and_then(|r| ref_pair(r).map(|p| (r, p)))
        && !out
            .iter()
            .any(|m| m.provider_id == provider_id && m.model_id == model_id)
    {
        out.push(BaseModel {
            provider_id: provider_id.to_owned(),
            model_id: model_id.to_owned(),
            provider_label: agent
                .provider_names
                .get(provider_id)
                .cloned()
                .unwrap_or_else(|| provider_id.to_owned()),
            name: rune_theme_codenomad::catalogue::format(
                crate::strings::locale(),
                "modelSelector.unavailableModel",
                &[("model", model_id)],
            ),
            reference: reference.clone(),
            has_variant: false,
            unavailable: true,
        });
    }
    out.sort_by(|a, b| {
        a.provider_label
            .to_lowercase()
            .cmp(&b.provider_label.to_lowercase())
            .then_with(|| {
                a.provider_id
                    .to_lowercase()
                    .cmp(&b.provider_id.to_lowercase())
            })
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.model_id.to_lowercase().cmp(&b.model_id.to_lowercase()))
    });
    out
}

fn is_favorite(favorites: &[(String, String)], provider_id: &str, model_id: &str) -> bool {
    !provider_id.is_empty()
        && !model_id.is_empty()
        && favorites
            .iter()
            .any(|(p, m)| p == provider_id && m == model_id)
}

fn matches_query(model: &BaseModel, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let search_text = format!(
        "{} {} {} {} {}/{}",
        model.name,
        model.provider_label,
        model.provider_id,
        model.model_id,
        model.provider_id,
        model.model_id
    )
    .to_lowercase();
    search_text.contains(query)
}

fn provider_heading(model: &BaseModel) -> String {
    let label = model.provider_label.trim();
    let id = model.provider_id.trim();
    match (label.is_empty(), id.is_empty()) {
        (false, false) if label != id => format!("{label} · {id}"),
        (false, _) => label.to_owned(),
        (true, false) => id.to_owned(),
        (true, true) => t("settings.providers.models.title").to_owned(),
    }
}

fn model_subtitle(model: &BaseModel) -> Option<String> {
    let provider = model.provider_label.trim();
    if !model.provider_id.is_empty() && !model.model_id.is_empty() {
        let full_id = format!("{}/{}", model.provider_id, model.model_id);
        if provider.is_empty() {
            Some(full_id)
        } else {
            Some(format!("{provider} • {full_id}"))
        }
    } else if !provider.is_empty() {
        Some(provider.to_owned())
    } else {
        None
    }
}

/// Resolves the concrete catalog reference when picking a base model, applying the remembered
/// per-model thinking selection from `Owner::State` (or falling back to the current variant
/// when state preferences are unavailable).
pub(super) fn resolve_model_choice(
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
        if let Some(base) = agent.models.iter().find(|m| {
            ref_pair(&m.reference) == Some((provider_id, model_id))
                && ref_variant(&m.reference).is_none()
        }) {
            return base.reference.clone();
        }
        if let Some(first) = agent
            .models
            .iter()
            .find(|m| ref_pair(&m.reference) == Some((provider_id, model_id)))
        {
            return first.reference.clone();
        }
    }
    fallback.clone()
}

fn close_picker(s: &mut State, focus_trigger: bool, focus_visible: bool, tx: &mut Tx) {
    if let Some(agent) = s.agent.as_mut() {
        agent.close_picker();
    }
    s.composer.model_picker_active = None;
    if focus_trigger {
        tx.focus("composer-model-selector", focus_visible);
    }
}

fn model_visible(s: &State, model: &BaseModel) -> bool {
    crate::settings::is_model_visible(s, &model.provider_id, &model.model_id)
}

fn visible_groups(
    all: Vec<BaseModel>,
    query: &str,
    favorites: &[(String, String)],
    filter_favorites: bool,
    current_pair: Option<(&str, &str)>,
) -> Vec<(String, Vec<BaseModel>)> {
    let mut groups: Vec<(String, Vec<BaseModel>)> = Vec::new();
    for model in all.into_iter().filter(|m| {
        let in_mode = !filter_favorites
            || is_favorite(favorites, &m.provider_id, &m.model_id)
            || current_pair == Some((m.provider_id.as_str(), m.model_id.as_str()));
        in_mode && matches_query(m, query)
    }) {
        let heading = provider_heading(&model);
        if let Some((_, items)) = groups.iter_mut().find(|(label, _)| label == &heading) {
            items.push(model);
        } else {
            groups.push((heading, vec![model]));
        }
    }
    groups
}

fn flat_choices(groups: &[(String, Vec<BaseModel>)]) -> Vec<BaseModel> {
    groups
        .iter()
        .flat_map(|(_, items)| items)
        .filter(|item| !item.unavailable)
        .cloned()
        .collect()
}

pub(super) fn can_open(s: &State) -> bool {
    matches!(s.phase, Phase::Ready | Phase::Streaming)
        && s.agent
            .as_ref()
            .is_some_and(|agent| agent.online && (!agent.busy || agent.model_pick_pending()))
}

fn can_choose(s: &State) -> bool {
    can_open(s) && s.agent.as_ref().is_some_and(|agent| !agent.model_locked())
}

fn choose_base(s: &mut State, choice: &BaseModel, focus_visible: bool, tx: &mut Tx) {
    if choice.unavailable || !can_choose(s) || !model_visible(s, choice) {
        return;
    }
    let Some(agent) = s.agent.as_ref() else {
        return;
    };
    let reference = resolve_model_choice(
        s,
        agent,
        &choice.provider_id,
        &choice.model_id,
        &choice.reference,
    );
    let agent_id = super::selectors::effective_agent_id(s, agent).map(str::to_owned);
    if let Some(result) = s
        .agent
        .as_mut()
        .and_then(|agent| agent.pick_model(reference))
    {
        super::recall::remember_model_pick(
            s,
            &choice.provider_id,
            &choice.model_id,
            agent_id,
            result,
        );
        close_picker(s, true, focus_visible, tx);
    }
}

pub(super) fn overlay(s: &State, layer: &mut Vec<El>) {
    let Some(agent) = s.agent.as_ref().filter(|a| a.picker) else {
        return;
    };
    let scope = s.input_scope.clone();
    let disabled = !can_choose(s);
    let current_pair = agent.current.as_ref().and_then(ref_pair);
    let mut all = base_models(agent);
    all.retain(|model| model.unavailable || model_visible(s, model));
    let query = agent.search.text.trim().to_lowercase();
    let favorites = crate::settings::model_favorites(s);
    let favorites_only = crate::settings::model_favorites_only(s);
    let has_favorites = all
        .iter()
        .any(|m| !m.unavailable && is_favorite(&favorites, &m.provider_id, &m.model_id));
    let groups = visible_groups(
        all,
        &query,
        &favorites,
        favorites_only && has_favorites,
        current_pair,
    );
    let flat = flat_choices(&groups);
    let highlighted = (!flat.is_empty()).then(|| {
        s.composer
            .model_picker_active
            .map_or(0, |idx| idx.min(flat.len() - 1))
    });

    let toggle_scope = scope.clone();
    let search_active = !query.is_empty();
    let toggle_disabled = (!has_favorites && !favorites_only) || search_active;
    let toggle_label = if favorites_only {
        t("modelSelector.favoritesOnly.showAll")
    } else {
        t("modelSelector.favoritesOnly.toggle.ariaLabel")
    };
    let favorites_toggle = model_picker::favorites_toggle_button(
        toggle_label,
        favorites_only,
        toggle_disabled,
        move |s: &mut State, tx| {
            if !s.current_scope(&toggle_scope)
                || s.agent
                    .as_ref()
                    .is_some_and(|a| !a.search.text.trim().is_empty())
            {
                return;
            }
            let next = !crate::settings::model_favorites_only(s);
            crate::settings::set_model_favorites_only(s, next);
            s.composer.model_picker_active = Some(0);
            tx.live_only();
        },
    );

    let mut list = col().key("model-items").full_width().separate(Space::Xxs);
    let mut flat_index = 0usize;

    for (group_idx, (heading, items)) in groups.iter().enumerate() {
        list = list.child(model_picker::provider_section_heading(
            format!("model-group-{group_idx}"),
            heading,
        ));
        for item in items {
            let selected = current_pair
                == Some((item.provider_id.as_str(), item.model_id.as_str()))
                || (current_pair.is_none() && Some(&item.reference) == agent.current.as_ref());
            let is_highlighted = !item.unavailable && highlighted == Some(flat_index);
            let subtitle = model_subtitle(item);
            let favorite = is_favorite(&favorites, &item.provider_id, &item.model_id);
            let trailing = (!item.unavailable
                && !item.provider_id.is_empty()
                && !item.model_id.is_empty())
            .then(|| {
                let fav_scope = scope.clone();
                let fav_provider = item.provider_id.clone();
                let fav_model = item.model_id.clone();
                let fav_label = if favorite {
                    t("modelSelector.favorite.remove")
                } else {
                    t("modelSelector.favorite.add")
                };
                model_picker::model_favorite_button(
                    format!("model-fav-{}/{}", item.provider_id, item.model_id),
                    fav_label,
                    favorite,
                    move |s: &mut State, tx| {
                        if !s.current_scope(&fav_scope) {
                            return;
                        }
                        crate::settings::toggle_favorite_model(s, &fav_provider, &fav_model);
                        tx.live_only();
                    },
                )
            });
            let choice = item.clone();
            let press_scope = scope.clone();
            let hover_scope = scope.clone();
            let idx = flat_index;
            list = list.child(model_picker::model_picker_row_with_trailing(
                format!("model-{}", item.reference),
                &item.name,
                subtitle.as_deref(),
                selected,
                is_highlighted,
                disabled || item.unavailable,
                trailing,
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
            ));
            if !item.unavailable {
                flat_index += 1;
            }
        }
    }

    if groups.is_empty() {
        list = list.child(model_picker::model_picker_empty(t("unifiedPicker.empty")));
    }

    let list = crate::chat::reading::track_other_scroller_hover(
        list,
        crate::chat::reading::HOVER_MODEL_LIST,
    );

    let footer_scope = scope.clone();
    let footer = model_picker::manage_providers_footer(
        t("modelSelector.manageProviders"),
        move |s: &mut State, tx| {
            if !s.current_scope(&footer_scope) {
                return;
            }
            close_picker(s, false, false, tx);
            crate::settings::open_providers(s);
        },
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
        if event.key != Key::Enter && event.mods != rune::Mods::default() {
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
        Some(favorites_toggle),
        list,
        Some(footer),
        layer,
    );
}
