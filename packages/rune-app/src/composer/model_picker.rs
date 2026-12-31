//! The composer's model list: the session's deduplicated base models and what choosing one does.
use super::pre_session::{SelectorSource, selector_source};
use crate::{
    Phase, State,
    model_picker::{
        self, Candidate, Entry, Highlight, Host, Listing, ModelPreferences, entries, ref_pair,
    },
    screen,
    strings::t,
};
use rune::{El, Tx, edit::TextEdit};
use rune_theme_codenomad::composer::model_picker::ModelPickerFrame;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

pub(super) struct CatalogCache {
    models_len: usize,
    provider_names_len: usize,
    fingerprint: u64,
    locale: String,
    current_pair: Option<(String, String)>,
    unavailable_ref: Option<serde_json::Value>,
    models: Rc<Vec<Entry>>,
}

impl CatalogCache {
    fn matches(
        &self,
        source: SelectorSource<'_>,
        fingerprint: u64,
        locale: &str,
        current_pair: Option<(&str, &str)>,
    ) -> bool {
        self.models_len == source.models.len()
            && self.provider_names_len == source.provider_names.len()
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
                .is_none_or(|r| Some(r) == source.current)
    }
}

fn ref_variant(reference: &serde_json::Value) -> Option<&str> {
    reference
        .get("variant")
        .and_then(|v| v.as_str())
        .filter(|v| !v.is_empty())
}

fn catalog_fingerprint(source: SelectorSource<'_>) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.models.len().hash(&mut hasher);
    for model in source.models {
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
    source.provider_names.len().hash(&mut hasher);
    for (k, v) in source.provider_names {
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

/// Deduplicates `source.models` by `(providerID, id)`, preferring the base (variant-free) entry
/// so thinking levels never pollute the model picker as flat rows.
fn build_base_models(source: SelectorSource<'_>, locale: &str) -> (Vec<Entry>, bool) {
    let mut candidates: Vec<Candidate> = Vec::new();
    let mut has_variants: Vec<bool> = Vec::new();
    let mut index_by_pair: HashMap<(&str, &str), usize> =
        HashMap::with_capacity(source.models.len());
    for model in source.models {
        let pair_key = match ref_pair(&model.reference) {
            Some((p, id)) => (p, id),
            None => ("", model.label.as_str()),
        };
        let has_variant = ref_variant(&model.reference).is_some();
        if let Some(&idx) = index_by_pair.get(&pair_key) {
            if has_variants[idx] && !has_variant {
                let existing = &mut candidates[idx];
                let (parsed_provider, name) = split_provider_and_name(&model.label, pair_key.0);
                let provider_label = source
                    .provider_names
                    .get(pair_key.0)
                    .cloned()
                    .unwrap_or(parsed_provider);
                existing.provider_label = provider_label;
                existing.name = name;
                existing.reference = model.reference.clone();
                has_variants[idx] = false;
            }
            continue;
        }
        let (parsed_provider, name) = split_provider_and_name(&model.label, pair_key.0);
        let provider_label = source
            .provider_names
            .get(pair_key.0)
            .cloned()
            .unwrap_or(parsed_provider);
        let idx = candidates.len();
        candidates.push(Candidate {
            provider_id: pair_key.0.to_owned(),
            model_id: pair_key.1.to_owned(),
            provider_label,
            name,
            reference: model.reference.clone(),
            unavailable: false,
        });
        has_variants.push(has_variant);
        index_by_pair.insert(pair_key, idx);
    }
    let mut added_unavailable = false;
    if let Some((reference, (provider_id, model_id))) =
        source.current.and_then(|r| ref_pair(r).map(|p| (r, p)))
        && !index_by_pair.contains_key(&(provider_id, model_id))
    {
        candidates.push(Candidate {
            provider_id: provider_id.to_owned(),
            model_id: model_id.to_owned(),
            provider_label: source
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
            unavailable: true,
        });
        added_unavailable = true;
    }
    (entries(candidates), added_unavailable)
}

fn cached_base_models(s: &State, source: SelectorSource<'_>) -> Rc<Vec<Entry>> {
    let locale = crate::strings::locale();
    let current_pair = source.current.and_then(ref_pair);
    let fingerprint = catalog_fingerprint(source);
    if let Some(cache) = s.composer.model_picker_cache.borrow().as_ref()
        && cache.matches(source, fingerprint, locale, current_pair)
    {
        return Rc::clone(&cache.models);
    }
    let (models, added_unavailable) = build_base_models(source, locale);
    let models = Rc::new(models);
    *s.composer.model_picker_cache.borrow_mut() = Some(CatalogCache {
        models_len: source.models.len(),
        provider_names_len: source.provider_names.len(),
        fingerprint,
        locale: locale.to_owned(),
        current_pair: current_pair.map(|(p, m)| (p.to_owned(), m.to_owned())),
        unavailable_ref: added_unavailable.then(|| source.current.cloned()).flatten(),
        models: Rc::clone(&models),
    });
    models
}

/// Preserve the session variant only when reselecting its current model.
pub(super) fn resolve_model_choice(
    source: SelectorSource<'_>,
    provider_id: &str,
    model_id: &str,
    fallback: &serde_json::Value,
) -> serde_json::Value {
    if !provider_id.is_empty() && !model_id.is_empty() {
        if let Some(current) = source.current
            && ref_pair(current) == Some((provider_id, model_id))
            && source.models.iter().any(|m| m.reference == *current)
        {
            return current.clone();
        }
        if let Some(base) = source.models.iter().find(|m| {
            ref_pair(&m.reference) == Some((provider_id, model_id))
                && ref_variant(&m.reference).is_none()
        }) {
            return base.reference.clone();
        }
        if let Some(first) = source
            .models
            .iter()
            .find(|m| ref_pair(&m.reference) == Some((provider_id, model_id)))
        {
            return first.reference.clone();
        }
    }
    fallback.clone()
}

pub(super) fn is_open(s: &State) -> bool {
    selector_source(s).is_some_and(|source| source.picker_open)
}

pub(super) fn close_open(s: &mut State) -> bool {
    let mut closed = false;
    if let Some(agent) = s.agent.as_mut()
        && agent.picker
    {
        agent.close_picker();
        closed = true;
    }
    if s.composer.pre_session.close_picker() {
        closed = true;
    }
    closed
}

pub(super) fn search_composing(s: &State) -> bool {
    selector_source(s).is_some_and(|source| source.picker_open && source.search.is_composing())
}

fn close_picker(s: &mut State, focus_trigger: bool, focus_visible: bool, tx: &mut Tx) {
    let _ = close_open(s);
    s.composer.model_picker_active = None;
    s.composer.model_picker_id = None;
    if focus_trigger {
        tx.focus("composer-model-selector", focus_visible);
    }
}

pub(super) fn can_open(s: &State) -> bool {
    if let Some(agent) = s.agent.as_ref() {
        return matches!(s.phase, Phase::Ready | Phase::Streaming)
            && agent.online
            && (!agent.busy || agent.model_pick_pending());
    }
    s.composer.pre_session.can_open(s)
}

fn can_choose(s: &State) -> bool {
    if let Some(agent) = s.agent.as_ref() {
        return can_open(s) && !agent.model_locked();
    }
    s.composer.pre_session.can_open(s)
}

fn choose_base(s: &mut State, choice: &Entry, focus_visible: bool, tx: &mut Tx) {
    if choice.unavailable
        || !can_choose(s)
        || !crate::settings::is_model_visible(s, &choice.provider_id, &choice.model_id)
    {
        return;
    }
    let Some(source) = selector_source(s) else {
        return;
    };
    let reference = resolve_model_choice(
        source,
        &choice.provider_id,
        &choice.model_id,
        &choice.reference,
    );
    let agent_id = super::selectors::effective_agent_id(source).map(str::to_owned);
    if s.agent.is_some() {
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
    } else if s.no_session_composer_active() && s.composer.pre_session.choose_model(reference) {
        close_picker(s, true, focus_visible, tx);
    }
}

struct ComposerHost {
    scope: Rc<()>,
    preferences: Rc<dyn ModelPreferences>,
}

impl Host for ComposerHost {
    type State = State;

    fn live(&self, s: &mut State) -> bool {
        s.current_scope(&self.scope)
    }

    fn search<'a>(&self, s: &'a mut State) -> &'a mut TextEdit {
        s.editor(&self.scope, screen::Editor::Model)
    }

    fn highlight<'a>(&self, s: &'a mut State) -> Option<Highlight<'a>> {
        Some((
            &mut s.composer.model_picker_active,
            &mut s.composer.model_picker_id,
        ))
    }

    fn choose(&self, s: &mut State, entry: &Entry, focus_visible: bool, tx: &mut Tx) {
        choose_base(s, entry, focus_visible, tx);
    }

    fn close(&self, s: &mut State, focus_trigger: bool, focus_visible: bool, tx: &mut Tx) {
        close_picker(s, focus_trigger, focus_visible, tx);
    }

    fn preferences(&self) -> &dyn ModelPreferences {
        &*self.preferences
    }

    fn manages_providers(&self) -> bool {
        true
    }

    fn open_providers(&self, s: &mut State, _: &mut Tx) {
        crate::settings::open_providers(s);
    }

    fn decorate_list(&self, list: El) -> El {
        crate::scroll_hover::track_other_scroller_hover(list, crate::scroll_hover::HOVER_MODEL_LIST)
    }
}

pub(super) fn overlay(s: &State, layer: &mut Vec<El>) {
    let Some(source) = selector_source(s).filter(|src| src.picker_open) else {
        return;
    };
    let host = ComposerHost {
        scope: s.input_scope.clone(),
        preferences: s.settings.shared.clone(),
    };
    model_picker::overlay(
        host,
        Listing {
            entries: cached_base_models(s, source),
            search: source.search,
            current: source.current,
            active: (
                s.composer.model_picker_active,
                s.composer.model_picker_id.as_ref(),
            ),
            keep_current: false,
            disabled: !can_choose(s),
            frame: &ModelPickerFrame::COMPOSER,
            anchor: "composer-model-selector",
            label: t("settings.providers.models.title"),
            viewport_width: Some(s.shell.width()),
        },
        layer,
    );
}
