//! Floating anchored model picker overlay with deduplicated base models grouped by provider.
use crate::{Phase, State, screen, strings::t};
use rune::{El, Key, KeyEvent, Tx, col};
use rune_theme_codenomad::{Space, composer::model_picker, layout::Layout};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

struct BaseModel {
    provider_id: String,
    model_id: String,
    name: String,
    reference: serde_json::Value,
    unavailable: bool,
    provider_heading: String,
    subtitle: Option<String>,
    row_key: String,
    fav_key: String,
    search_haystack: String,
}

pub(super) struct CatalogCache {
    models_len: usize,
    provider_names_len: usize,
    fingerprint: u64,
    locale: String,
    current_pair: Option<(String, String)>,
    unavailable_ref: Option<serde_json::Value>,
    models: Rc<Vec<BaseModel>>,
}

impl CatalogCache {
    fn matches(
        &self,
        agent: &crate::agent::Ui,
        fingerprint: u64,
        locale: &str,
        current_pair: Option<(&str, &str)>,
    ) -> bool {
        self.models_len == agent.models.len()
            && self.provider_names_len == agent.provider_names.len()
            && self.fingerprint == fingerprint
            && self.locale == locale
            && self
                .current_pair
                .as_ref()
                .map(|(p, m)| (p.as_str(), m.as_str()))
                == current_pair
            && self
                .unavailable_ref
                .as_ref()
                .is_none_or(|r| Some(r) == agent.current.as_ref())
    }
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

fn catalog_fingerprint(agent: &crate::agent::Ui) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    agent.models.len().hash(&mut hasher);
    for model in &agent.models {
        model.label.hash(&mut hasher);
        match ref_pair(&model.reference) {
            Some((provider, id)) => {
                1u8.hash(&mut hasher);
                provider.hash(&mut hasher);
                id.hash(&mut hasher);
                ref_variant(&model.reference).hash(&mut hasher);
                if let Some(obj) = model.reference.as_object() {
                    obj.len().hash(&mut hasher);
                }
            }
            None => {
                0u8.hash(&mut hasher);
                model.reference.to_string().hash(&mut hasher);
            }
        }
    }
    agent.provider_names.len().hash(&mut hasher);
    for (k, v) in &agent.provider_names {
        k.hash(&mut hasher);
        v.hash(&mut hasher);
    }
    hasher.finish()
}

fn split_provider_and_name(label: &str, provider_id: &str) -> (String, String) {
    let mut parts = label.split(" · ");
    let first = parts.next().unwrap_or(label).trim();
    match parts.next().map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => (first.to_owned(), name.to_owned()),
        None => (provider_id.to_owned(), first.to_owned()),
    }
}

fn build_provider_heading(provider_label: &str, provider_id: &str) -> String {
    let label = provider_label.trim();
    let id = provider_id.trim();
    match (label.is_empty(), id.is_empty()) {
        (false, false) if label != id => format!("{label} · {id}"),
        (false, _) => label.to_owned(),
        (true, false) => id.to_owned(),
        (true, true) => t("settings.providers.models.title").to_owned(),
    }
}

fn build_model_subtitle(provider_label: &str, provider_id: &str, model_id: &str) -> Option<String> {
    let provider = provider_label.trim();
    if !provider_id.is_empty() && !model_id.is_empty() {
        let full_id = format!("{provider_id}/{model_id}");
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

struct PendingBaseModel {
    provider_id: String,
    model_id: String,
    provider_label: String,
    name: String,
    reference: serde_json::Value,
    has_variant: bool,
    unavailable: bool,
}

/// Deduplicates `agent.models` by `(providerID, id)`, preferring the base (variant-free) entry
/// so thinking levels never pollute the model picker as flat rows.
fn build_base_models(agent: &crate::agent::Ui, locale: &str) -> (Vec<BaseModel>, bool) {
    let mut entries: Vec<PendingBaseModel> = Vec::new();
    let mut index_by_pair: HashMap<(&str, &str), usize> =
        HashMap::with_capacity(agent.models.len());
    for model in &agent.models {
        let pair_key = match ref_pair(&model.reference) {
            Some((p, id)) => (p, id),
            None => ("", model.label.as_str()),
        };
        let has_variant = ref_variant(&model.reference).is_some();
        if let Some(&idx) = index_by_pair.get(&pair_key) {
            let existing = &mut entries[idx];
            if existing.has_variant && !has_variant {
                let (parsed_provider, name) = split_provider_and_name(&model.label, pair_key.0);
                let provider_label = agent
                    .provider_names
                    .get(pair_key.0)
                    .cloned()
                    .unwrap_or(parsed_provider);
                existing.provider_label = provider_label;
                existing.name = name;
                existing.reference = model.reference.clone();
                existing.has_variant = false;
            }
            continue;
        }
        let (parsed_provider, name) = split_provider_and_name(&model.label, pair_key.0);
        let provider_label = agent
            .provider_names
            .get(pair_key.0)
            .cloned()
            .unwrap_or(parsed_provider);
        let idx = entries.len();
        entries.push(PendingBaseModel {
            provider_id: pair_key.0.to_owned(),
            model_id: pair_key.1.to_owned(),
            provider_label,
            name,
            reference: model.reference.clone(),
            has_variant,
            unavailable: false,
        });
        index_by_pair.insert(pair_key, idx);
    }
    let mut added_unavailable = false;
    if let Some((reference, (provider_id, model_id))) = agent
        .current
        .as_ref()
        .and_then(|r| ref_pair(r).map(|p| (r, p)))
        && !index_by_pair.contains_key(&(provider_id, model_id))
    {
        entries.push(PendingBaseModel {
            provider_id: provider_id.to_owned(),
            model_id: model_id.to_owned(),
            provider_label: agent
                .provider_names
                .get(provider_id)
                .cloned()
                .unwrap_or_else(|| provider_id.to_owned()),
            name: rune_theme_codenomad::catalogue::format(
                locale,
                "modelSelector.unavailableModel",
                &[("model", model_id)],
            ),
            reference: reference.clone(),
            has_variant: false,
            unavailable: true,
        });
        added_unavailable = true;
    }
    let mut keyed: Vec<((String, String, String, String), PendingBaseModel)> = entries
        .into_iter()
        .map(|entry| {
            let sort_key = (
                entry.provider_label.to_lowercase(),
                entry.provider_id.to_lowercase(),
                entry.name.to_lowercase(),
                entry.model_id.to_lowercase(),
            );
            (sort_key, entry)
        })
        .collect();
    keyed.sort_by(|(a, _), (b, _)| a.cmp(b));
    let models = keyed
        .into_iter()
        .map(|((provider_label_lc, provider_id_lc, name_lc, model_id_lc), entry)| {
            let provider_heading = build_provider_heading(&entry.provider_label, &entry.provider_id);
            let subtitle =
                build_model_subtitle(&entry.provider_label, &entry.provider_id, &entry.model_id);
            let row_key = format!("model-{}", entry.reference);
            let fav_key = format!("model-fav-{}/{}", entry.provider_id, entry.model_id);
            let search_haystack = format!(
                "{name_lc} {provider_label_lc} {provider_id_lc} {model_id_lc} {provider_id_lc}/{model_id_lc}"
            );
            BaseModel {
                provider_id: entry.provider_id,
                model_id: entry.model_id,
                name: entry.name,
                reference: entry.reference,
                unavailable: entry.unavailable,
                provider_heading,
                subtitle,
                row_key,
                fav_key,
                search_haystack,
            }
        })
        .collect();
    (models, added_unavailable)
}

fn cached_base_models(s: &State, agent: &crate::agent::Ui) -> Rc<Vec<BaseModel>> {
    let locale = crate::strings::locale();
    let current_pair = agent.current.as_ref().and_then(ref_pair);
    let fingerprint = catalog_fingerprint(agent);
    if let Some(cache) = s.composer.model_picker_cache.borrow().as_ref()
        && cache.matches(agent, fingerprint, locale, current_pair)
    {
        return Rc::clone(&cache.models);
    }
    let (models, added_unavailable) = build_base_models(agent, locale);
    let models = Rc::new(models);
    *s.composer.model_picker_cache.borrow_mut() = Some(CatalogCache {
        models_len: agent.models.len(),
        provider_names_len: agent.provider_names.len(),
        fingerprint,
        locale: locale.to_owned(),
        current_pair: current_pair.map(|(p, m)| (p.to_owned(), m.to_owned())),
        unavailable_ref: added_unavailable.then(|| agent.current.clone()).flatten(),
        models: Rc::clone(&models),
    });
    models
}

fn is_favorite(favorites: &HashSet<(&str, &str)>, provider_id: &str, model_id: &str) -> bool {
    !provider_id.is_empty() && !model_id.is_empty() && favorites.contains(&(provider_id, model_id))
}

fn matches_query(model: &BaseModel, query: &str) -> bool {
    query.is_empty() || model.search_haystack.contains(query)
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

fn visible_groups<'a>(
    all: &'a [BaseModel],
    visible_indices: &[usize],
    query: &str,
    favorites: &HashSet<(&str, &str)>,
    filter_favorites: bool,
    current_pair: Option<(&str, &str)>,
) -> Vec<(&'a str, Vec<usize>)> {
    let mut groups: Vec<(&'a str, Vec<usize>)> = Vec::new();
    let mut group_index: HashMap<&'a str, usize> = HashMap::new();
    for &idx in visible_indices {
        let m = &all[idx];
        let in_mode = !filter_favorites
            || is_favorite(favorites, &m.provider_id, &m.model_id)
            || current_pair == Some((m.provider_id.as_str(), m.model_id.as_str()));
        if !in_mode || !matches_query(m, query) {
            continue;
        }
        let heading = m.provider_heading.as_str();
        if let Some(&g_idx) = group_index.get(heading) {
            groups[g_idx].1.push(idx);
        } else {
            let g_idx = groups.len();
            groups.push((heading, vec![idx]));
            group_index.insert(heading, g_idx);
        }
    }
    groups
}

fn flat_choices(all: &[BaseModel], groups: &[(&str, Vec<usize>)]) -> Vec<usize> {
    groups
        .iter()
        .flat_map(|(_, items)| items.iter().copied())
        .filter(|&idx| !all[idx].unavailable)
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
    let all = cached_base_models(s, agent);
    let query = agent.search.text.trim().to_lowercase();
    let favorites_vec = crate::settings::model_favorites(s);
    let favorites: HashSet<(&str, &str)> = favorites_vec
        .iter()
        .map(|(p, m)| (p.as_str(), m.as_str()))
        .collect();
    let hidden = crate::settings::hidden_models(s);
    let favorites_only = crate::settings::model_favorites_only(s);
    let mut visible_indices = Vec::with_capacity(all.len());
    let mut has_favorites = false;
    for (idx, model) in all.iter().enumerate() {
        let visible = model.unavailable
            || hidden.is_empty()
            || !hidden
                .get(&model.provider_id)
                .is_some_and(|ids| ids.contains(&model.model_id));
        if visible {
            if !model.unavailable && is_favorite(&favorites, &model.provider_id, &model.model_id) {
                has_favorites = true;
            }
            visible_indices.push(idx);
        }
    }
    let groups = visible_groups(
        &all,
        &visible_indices,
        &query,
        &favorites,
        favorites_only && has_favorites,
        current_pair,
    );
    let flat = flat_choices(&all, &groups);
    let active_default = flat
        .iter()
        .position(|&model_idx| {
            let item = &all[model_idx];
            current_pair == Some((item.provider_id.as_str(), item.model_id.as_str()))
                || (current_pair.is_none() && Some(&item.reference) == agent.current.as_ref())
        })
        .unwrap_or(0);
    let highlighted = (!flat.is_empty()).then(|| {
        s.composer
            .model_picker_active
            .map_or(active_default, |idx| idx.min(flat.len() - 1))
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
        for &model_idx in items {
            let item = &all[model_idx];
            let selected = current_pair
                == Some((item.provider_id.as_str(), item.model_id.as_str()))
                || (current_pair.is_none() && Some(&item.reference) == agent.current.as_ref());
            let is_highlighted = !item.unavailable && highlighted == Some(flat_index);
            let favorite = is_favorite(&favorites, &item.provider_id, &item.model_id);
            let trailing =
                (!item.unavailable && !item.provider_id.is_empty() && !item.model_id.is_empty())
                    .then(|| {
                        let fav_scope = scope.clone();
                        let fav_models = Rc::clone(&all);
                        let fav_label = if favorite {
                            t("modelSelector.favorite.remove")
                        } else {
                            t("modelSelector.favorite.add")
                        };
                        model_picker::model_favorite_button(
                            item.fav_key.clone(),
                            fav_label,
                            favorite,
                            move |s: &mut State, tx| {
                                if !s.current_scope(&fav_scope) {
                                    return;
                                }
                                let target = &fav_models[model_idx];
                                let was_favorites_only = crate::settings::model_favorites_only(s);
                                crate::settings::toggle_favorite_model(
                                    s,
                                    &target.provider_id,
                                    &target.model_id,
                                );
                                if was_favorites_only
                                    && tx.focused().is_some_and(|k| k.starts_with("model-fav-"))
                                {
                                    tx.focus("model-search", tx.focus_visible());
                                } else {
                                    tx.live_only();
                                }
                            },
                        )
                    });
            let press_models = Rc::clone(&all);
            let press_scope = scope.clone();
            let hover_scope = scope.clone();
            let idx = flat_index;
            list = list.child(model_picker::model_picker_row_with_trailing(
                item.row_key.clone(),
                &item.name,
                item.subtitle.as_deref(),
                selected,
                is_highlighted,
                disabled || item.unavailable,
                trailing,
                move |s: &mut State, tx| {
                    if !s.current_scope(&press_scope) {
                        return;
                    }
                    choose_base(s, &press_models[model_idx], false, tx);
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
    let key_models = Rc::clone(&all);
    let key_choices = flat;
    let on_key_preview = move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
        if !s.current_scope(&key_scope) {
            return false;
        }
        let in_search_input =
            tx.focus_within("model-search") && !tx.focus_within("model-search-clear");
        let text_mods = !(event.mods.ctrl || event.mods.cmd || event.mods.alt || event.mods.logo);
        if matches!(event.key, Key::Text(_) | Key::Backspace | Key::Delete)
            && text_mods
            && in_search_input
        {
            s.composer.model_picker_active = Some(0);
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
                let len = key_choices.len();
                let current = s
                    .composer
                    .model_picker_active
                    .unwrap_or(active_default)
                    .min(len - 1);
                let next = (current + 1) % len;
                s.composer.model_picker_active = Some(next);
                if let Some(&model_idx) = key_choices.get(next) {
                    tx.scroll_into_view_in("model-list", &key_models[model_idx].row_key);
                }
                true
            }
            Key::Up if !key_choices.is_empty() => {
                let len = key_choices.len();
                let current = s
                    .composer
                    .model_picker_active
                    .unwrap_or(active_default)
                    .min(len - 1);
                let next = (current + len - 1) % len;
                s.composer.model_picker_active = Some(next);
                if let Some(&model_idx) = key_choices.get(next) {
                    tx.scroll_into_view_in("model-list", &key_models[model_idx].row_key);
                }
                true
            }
            Key::Home if !key_choices.is_empty() && !in_search_input => {
                s.composer.model_picker_active = Some(0);
                if let Some(&model_idx) = key_choices.first() {
                    tx.scroll_into_view_in("model-list", &key_models[model_idx].row_key);
                }
                true
            }
            Key::End if !key_choices.is_empty() && !in_search_input => {
                let next = key_choices.len() - 1;
                s.composer.model_picker_active = Some(next);
                if let Some(&model_idx) = key_choices.get(next) {
                    tx.scroll_into_view_in("model-list", &key_models[model_idx].row_key);
                }
                true
            }
            Key::Enter if in_search_input => {
                if !tx.key_repeat() && !key_choices.is_empty() {
                    let idx = s
                        .composer
                        .model_picker_active
                        .unwrap_or(active_default)
                        .min(key_choices.len() - 1);
                    if let Some(&model_idx) = key_choices.get(idx) {
                        choose_base(s, &key_models[model_idx], true, tx);
                    }
                }
                true
            }
            _ => false,
        }
    };

    let clear_scope = scope.clone();
    model_picker::model_picker_popover(
        "composer-model-selector",
        t("settings.providers.models.title"),
        &agent.search,
        t("modelSelector.placeholder.search"),
        t("sessionList.status.clear"),
        screen::edit(&scope, screen::Editor::Model),
        move |s: &mut State, tx| {
            if s.current_scope(&clear_scope)
                && let Some(agent) = s.agent.as_mut()
            {
                *agent.search = rune::TextEdit::new("");
                s.composer.model_picker_active = None;
                tx.focus("model-search", tx.focus_visible());
            }
        },
        on_key_preview,
        move |s: &mut State, tx| {
            if s.current_scope(&dismiss_scope) {
                close_picker(s, false, false, tx);
            }
        },
        Some(favorites_toggle),
        list,
        Some(footer),
        Some(s.shell.width()),
        layer,
    );
}
