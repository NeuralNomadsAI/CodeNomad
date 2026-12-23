//! Sorted picker rows with their headings, subtitles, keys and search text.
use crate::strings::t;

pub(crate) fn ref_pair(reference: &serde_json::Value) -> Option<(&str, &str)> {
    let provider = reference.get("providerID")?.as_str()?;
    let id = reference.get("id")?.as_str()?;
    (!provider.is_empty() && !id.is_empty()).then_some((provider, id))
}

/// One base model before sorting.
pub(crate) struct Candidate {
    pub provider_id: String,
    pub model_id: String,
    pub provider_label: String,
    pub name: String,
    pub reference: serde_json::Value,
    pub unavailable: bool,
}

pub(crate) struct Entry {
    pub provider_id: String,
    pub model_id: String,
    pub name: String,
    pub reference: serde_json::Value,
    pub unavailable: bool,
    /// The caller's "no model" row: first and unstarred, shown while not searching.
    pub default: bool,
    pub(super) provider_heading: String,
    pub(super) subtitle: Option<String>,
    pub(super) row_key: String,
    pub(super) fav_key: String,
    pub(super) search_haystack: String,
}

impl Entry {
    pub(super) fn default_choice(name: &str) -> Self {
        Self {
            provider_id: String::new(),
            model_id: String::new(),
            name: name.to_owned(),
            reference: serde_json::Value::Null,
            unavailable: false,
            default: true,
            provider_heading: String::new(),
            subtitle: None,
            row_key: "model-default".to_owned(),
            fav_key: String::new(),
            search_haystack: String::new(),
        }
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

/// Rows ordered by provider, then model name.
pub(crate) fn entries(candidates: Vec<Candidate>) -> Vec<Entry> {
    let mut keyed: Vec<((String, String, String, String), Candidate)> = candidates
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
    keyed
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
            Entry {
                provider_id: entry.provider_id,
                model_id: entry.model_id,
                name: entry.name,
                reference: entry.reference,
                unavailable: entry.unavailable,
                default: false,
                provider_heading,
                subtitle,
                row_key,
                fav_key,
                search_haystack,
            }
        })
        .collect()
}
