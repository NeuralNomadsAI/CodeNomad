//! Per-provider model visibility manager (`PR30`), mirroring Solid `ProviderModelVisibilityManager`.
use super::{Catalog, Target};
use crate::{platform, strings::t};
use codenomad_client::{
    Receiver, bounded,
    settings::{
        Owner, PatchOutcome,
        provider_auth::{ListedProvider, ProviderModel},
    },
};
use rune::{El, TextEdit, Waker, col, text};
use rune_theme_codenomad::{
    Space, TextRole, field_kit,
    layout::{self, Layout},
    settings as chrome,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

enum Reply {
    Loaded(Option<Value>),
    Saved(PatchOutcome),
}

#[derive(Default)]
pub(super) struct Visibility {
    pub(super) provider_id: Option<String>,
    pub(super) search: TextEdit,
    pub(super) info_open: bool,
    loaded: bool,
    owner: Option<String>,
    hidden: BTreeMap<String, BTreeSet<String>>,
    pending_patch: Option<BTreeMap<String, Vec<String>>>,
    flight: Option<Receiver<Reply>>,
    save_failed: bool,
}

impl Visibility {
    pub(super) fn is_open(&self) -> bool {
        self.provider_id.is_some()
    }

    pub(super) fn open(&mut self, provider_id: String) {
        self.provider_id = Some(provider_id);
        self.search = TextEdit::default();
        self.info_open = false;
        self.save_failed = false;
    }

    pub(super) fn close(&mut self) {
        self.provider_id = None;
        self.search = TextEdit::default();
        self.info_open = false;
        self.save_failed = false;
    }

    pub(super) fn suspend(&mut self) {
        self.close();
        self.flight = None;
        self.pending_patch = None;
        self.loaded = false;
        self.owner = None;
    }

    fn apply_config(&mut self, doc: &Value) {
        self.hidden.clear();
        if let Some(map) = doc["settings"]["modelVisibility"].as_object() {
            for (pid, entry) in map {
                let ids: BTreeSet<String> = entry["hiddenModelIds"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                if !ids.is_empty() {
                    self.hidden.insert(pid.clone(), ids);
                }
            }
        }
        self.loaded = true;
    }

    pub(super) fn poll(&mut self, target: Option<&Target>, wake: Option<&Waker>) -> bool {
        let Some(target) = target else {
            return false;
        };
        if self.provider_id.is_none() {
            return false;
        }
        let backend = target.backend();
        let owner = backend.client_id.as_str();
        let mut changed = false;
        if self.owner.as_deref() != Some(owner) {
            self.owner = Some(owner.to_owned());
            self.loaded = false;
            self.flight = None;
            changed = true;
        }
        if let Some(rx) = &self.flight {
            match rx.try_recv() {
                Ok(Reply::Loaded(Some(doc))) => {
                    self.flight = None;
                    self.apply_config(&doc);
                    changed = true;
                }
                Ok(Reply::Loaded(None)) => {
                    self.flight = None;
                    self.loaded = true;
                    changed = true;
                }
                Ok(Reply::Saved(PatchOutcome::Applied(doc))) => {
                    self.flight = None;
                    self.save_failed = false;
                    self.apply_config(&doc);
                    changed = true;
                }
                Ok(Reply::Saved(_)) => {
                    self.flight = None;
                    self.save_failed = true;
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.flight = None;
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        if self.flight.is_none()
            && let Some(updates) = self.pending_patch.take()
        {
            let mut visibility_map = Map::new();
            for (pid, ids) in updates {
                visibility_map.insert(pid, json!({ "hiddenModelIds": ids }));
            }
            let patch = json!({ "settings": { "modelVisibility": Value::Object(visibility_map) } });
            let (tx, rx) = bounded(1);
            self.flight = Some(rx);
            let backend = backend.clone();
            let wake = wake.cloned();
            platform::spawn(async move {
                let outcome = Owner::Config.patch(&backend, &patch, false).await;
                let _ = tx.send(Reply::Saved(outcome)).await;
                if let Some(wake) = wake {
                    wake();
                }
            });
            changed = true;
        } else if self.flight.is_none() && !self.loaded {
            let (tx, rx) = bounded(1);
            self.flight = Some(rx);
            let backend = backend.clone();
            let wake = wake.cloned();
            platform::spawn(async move {
                let doc = Owner::Config.read(&backend).await.ok();
                let _ = tx.send(Reply::Loaded(doc)).await;
                if let Some(wake) = wake {
                    wake();
                }
            });
            changed = true;
        }
        changed
    }

    fn is_hidden(&self, provider_id: &str, model_id: &str) -> bool {
        self.hidden
            .get(provider_id)
            .is_some_and(|ids| ids.contains(model_id))
    }

    fn toggle_model(&mut self, provider_id: &str, model_id: &str) {
        self.save_failed = false;
        let entry = self.hidden.entry(provider_id.to_owned()).or_default();
        if !entry.remove(model_id) {
            entry.insert(model_id.to_owned());
        }
        let ids: Vec<String> = entry.iter().cloned().collect();
        self.pending_patch
            .get_or_insert_with(BTreeMap::new)
            .insert(provider_id.to_owned(), ids);
    }

    fn set_all_visible(&mut self, models: &[ProviderModel], visible: bool) {
        self.save_failed = false;
        let mut by_provider: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for model in models {
            by_provider
                .entry(model.provider_id.clone())
                .or_default()
                .push(model.id.clone());
        }
        let patch = self.pending_patch.get_or_insert_with(BTreeMap::new);
        for (pid, ids) in by_provider {
            let entry = self.hidden.entry(pid.clone()).or_default();
            if visible {
                for id in &ids {
                    entry.remove(id);
                }
            } else {
                for id in ids {
                    entry.insert(id);
                }
            }
            patch.insert(pid, entry.iter().cloned().collect());
        }
    }

    pub(super) fn view<S: 'static>(
        &self,
        provider: &ListedProvider,
        access: fn(&mut S) -> &mut Catalog,
    ) -> El {
        let mut models = provider.models.clone();
        models.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then_with(|| a.id.to_lowercase().cmp(&b.id.to_lowercase()))
        });
        let total = models.len();
        let visible_count = models
            .iter()
            .filter(|m| !self.is_hidden(&m.provider_id, &m.id))
            .count();
        let query = self.search.text.trim().to_lowercase();
        let filtered: Vec<ProviderModel> = if query.is_empty() {
            models.clone()
        } else {
            models
                .iter()
                .filter(|m| {
                    m.name.to_lowercase().contains(&query) || m.id.to_lowercase().contains(&query)
                })
                .cloned()
                .collect()
        };

        let title =
            t("settings.providers.modelVisibility.title").replace("{provider}", &provider.name);
        let back_btn = chrome::icon_label_action(
            "back",
            t("settings.providers.modelVisibility.back"),
            false,
            move |s: &mut S, _| access(s).visibility.close(),
        )
        .key("provider-model-visibility-back");
        let info_btn = chrome::info_tip(
            &title,
            t("settings.providers.modelVisibility.subtitle"),
            self.info_open,
            move |s: &mut S| {
                let vis = &mut access(s).visibility;
                vis.info_open = !vis.info_open;
            },
        )
        .key("provider-model-visibility-info");
        let search_input = layout::hinted_field(
            &self.search,
            t("settings.providers.modelVisibility.search.placeholder"),
        )
        .label(t("settings.providers.modelVisibility.search.label"))
        .input_mode(rune::InputMode::Search)
        .on_edit(move |s: &mut S| &mut access(s).visibility.search)
        .build(&field_kit(layout::dark()))
        .key("provider-model-visibility-search");
        let count_text = t("settings.providers.modelVisibility.count.visible")
            .replace("{visible}", &visible_count.to_string())
            .replace("{total}", &total.to_string());
        let all_models_show = models.clone();
        let show_all_btn = chrome::secondary_action(
            t("settings.providers.modelVisibility.actions.showAll"),
            total == 0,
            move |s: &mut S| access(s).visibility.set_all_visible(&all_models_show, true),
        )
        .key("provider-model-visibility-show-all");
        let all_models_hide = models;
        let hide_all_btn = chrome::secondary_action(
            t("settings.providers.modelVisibility.actions.hideAll"),
            total == 0,
            move |s: &mut S| {
                access(s)
                    .visibility
                    .set_all_visible(&all_models_hide, false)
            },
        )
        .key("provider-model-visibility-hide-all");

        let mut section = col()
            .key("provider-model-visibility")
            .full_width()
            .separate(Space::Sm)
            .child(chrome::model_visibility_header(back_btn, &title, info_btn))
            .child(chrome::model_visibility_toolbar(
                search_input,
                &count_text,
                show_all_btn,
                hide_all_btn,
            ));

        if self.save_failed {
            section = section.child(chrome::palette::save_error(t(
                "settings.providers.modelVisibility.save.failed",
            )));
        }

        if filtered.is_empty() {
            section = section.child(
                text(t("settings.providers.modelVisibility.list.empty"))
                    .text_role(TextRole::Small)
                    .role("status"),
            );
        } else {
            let list_label = t("settings.providers.modelVisibility.list.label")
                .replace("{provider}", &provider.name);
            let rows = filtered.into_iter().enumerate().map(|(index, model)| {
                let checked = !self.is_hidden(&model.provider_id, &model.id);
                let pid = model.provider_id.clone();
                let mid = model.id.clone();
                let display_name = if model.name.is_empty() {
                    model.id.clone()
                } else {
                    model.name.clone()
                };
                chrome::model_visibility_row(
                    &display_name,
                    &model.id,
                    checked,
                    false,
                    index == 0,
                    move |s: &mut S| access(s).visibility.toggle_model(&pid, &mid),
                )
                .key(format!("provider-model-row-{}", model.id))
            });
            section = section.child(chrome::model_visibility_list(&list_label, rows));
        }

        section
    }
}
