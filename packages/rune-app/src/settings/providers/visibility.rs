//! Per-provider model visibility manager, mirroring Solid `ProviderModelVisibilityManager`.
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
    Space, TextRole, info_trigger,
    layout::{self, Layout},
    search_field::SearchField,
    settings as chrome,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

enum Reply {
    Loaded(Result<Value, String>),
    Saved(PatchOutcome),
}

#[derive(Default)]
pub(super) struct Visibility {
    pub(super) provider_id: Option<String>,
    pub(super) search: TextEdit,
    pub(super) info_open: bool,
    loaded: bool,
    load_failed: bool,
    owner: Option<String>,
    confirmed_hidden: BTreeMap<String, BTreeSet<String>>,
    hidden: BTreeMap<String, BTreeSet<String>>,
    pending_patch: Option<BTreeMap<String, Vec<String>>>,
    flight: Option<Receiver<Reply>>,
    saving: bool,
    unconfirmed_owner: Option<String>,
    save_failed: bool,
}

impl Visibility {
    #[cfg(mobile)]
    pub(super) fn has_unresolved_write(&self) -> bool {
        self.saving || self.pending_patch.is_some() || self.unconfirmed_owner.is_some()
    }

    pub(super) fn is_open(&self) -> bool {
        self.provider_id.is_some()
    }

    pub(super) fn open(&mut self, provider_id: String) {
        self.provider_id = Some(provider_id);
        self.search = TextEdit::default();
        self.info_open = false;
        self.save_failed = false;
        if self.load_failed {
            self.load_failed = false;
        }
    }

    pub(super) fn close(&mut self) {
        self.provider_id = None;
        self.search = TextEdit::default();
        self.info_open = false;
        self.save_failed = false;
    }

    pub(super) fn suspend(&mut self) {
        self.close();
        if self.saving {
            self.unconfirmed_owner = self.owner.clone().or_else(|| Some(String::new()));
        }
        self.flight = None;
        self.saving = false;
        self.pending_patch = None;
        self.loaded = false;
        self.load_failed = false;
        self.owner = None;
        self.confirmed_hidden.clear();
        self.hidden.clear();
    }

    fn apply_config(&mut self, doc: &Value) {
        self.confirmed_hidden.clear();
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
                    self.confirmed_hidden.insert(pid.clone(), ids);
                }
            }
        }
        self.hidden = self.confirmed_hidden.clone();
        if let Some(pending) = &self.pending_patch {
            for (pid, ids) in pending {
                if ids.is_empty() {
                    self.hidden.remove(pid);
                } else {
                    self.hidden
                        .insert(pid.clone(), ids.iter().cloned().collect());
                }
            }
        }
        self.loaded = true;
        self.load_failed = false;
    }

    fn rollback_failed_save(&mut self) {
        self.saving = false;
        self.save_failed = true;
        self.pending_patch = None;
        self.hidden = self.confirmed_hidden.clone();
    }

    fn retry_load(&mut self) {
        self.load_failed = false;
        self.save_failed = false;
        self.loaded = false;
        self.flight = None;
        self.saving = false;
    }

    pub(super) fn poll(&mut self, target: Option<&Target>, wake: Option<&Waker>) -> bool {
        let Some(target) = target else {
            return false;
        };
        let open = self.provider_id.is_some();
        if !open && self.flight.is_none() && self.pending_patch.is_none() {
            return false;
        }
        let backend = target.backend();
        let owner = backend.client_id.as_str();
        let mut changed = false;
        if self.owner.as_deref() != Some(owner) {
            if self.saving {
                self.unconfirmed_owner = self.owner.clone().or_else(|| Some(String::new()));
            }
            self.owner = Some(owner.to_owned());
            self.loaded = false;
            self.load_failed = false;
            self.save_failed = false;
            self.flight = None;
            self.saving = false;
            self.pending_patch = None;
            self.confirmed_hidden.clear();
            self.hidden.clear();
            changed = true;
        }
        if let Some(rx) = &self.flight {
            match rx.try_recv() {
                Ok(Reply::Loaded(Ok(doc))) => {
                    self.flight = None;
                    if matches!(self.unconfirmed_owner.as_deref(), Some(u) if u.is_empty() || u == owner)
                    {
                        self.unconfirmed_owner = None;
                    }
                    self.apply_config(&doc);
                    changed = true;
                }
                Ok(Reply::Loaded(Err(_))) => {
                    self.flight = None;
                    self.loaded = false;
                    self.load_failed = true;
                    changed = true;
                }
                Ok(Reply::Saved(PatchOutcome::Applied(doc))) => {
                    self.flight = None;
                    self.saving = false;
                    if matches!(self.unconfirmed_owner.as_deref(), Some(u) if u.is_empty() || u == owner)
                    {
                        self.unconfirmed_owner = None;
                    }
                    self.save_failed = false;
                    self.apply_config(&doc);
                    changed = true;
                }
                Ok(Reply::Saved(PatchOutcome::Rejected)) => {
                    self.flight = None;
                    self.rollback_failed_save();
                    changed = true;
                }
                Ok(Reply::Saved(PatchOutcome::Uncertain)) => {
                    self.flight = None;
                    self.unconfirmed_owner = Some(owner.to_owned());
                    self.rollback_failed_save();
                    // Re-read authoritative server state since an uncertain PATCH may have landed.
                    self.loaded = false;
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.flight = None;
                    if self.saving {
                        self.unconfirmed_owner = Some(owner.to_owned());
                        self.rollback_failed_save();
                        self.loaded = false;
                    } else if !self.loaded {
                        self.load_failed = true;
                    }
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }
        if self.flight.is_none()
            && self.loaded
            && !self.load_failed
            && let Some(updates) = self.pending_patch.take()
        {
            let mut visibility_map = Map::new();
            for (pid, ids) in updates {
                visibility_map.insert(pid, json!({ "hiddenModelIds": ids }));
            }
            let patch = json!({ "settings": { "modelVisibility": Value::Object(visibility_map) } });
            let (tx, rx) = bounded(1);
            self.flight = Some(rx);
            self.saving = true;
            let backend = backend.clone();
            let wake = wake.cloned();
            #[cfg(mobile)]
            let marker_gen = crate::platform::storage::android_startup_generation();
            platform::spawn(async move {
                #[cfg(mobile)]
                let marker_ok =
                    crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                        .await
                        .is_ok();
                #[cfg(not(mobile))]
                let marker_ok = true;
                let outcome = if !marker_ok {
                    PatchOutcome::Rejected
                } else {
                    Owner::Config.patch(&backend, &patch, false).await
                };
                let _ = tx.send(Reply::Saved(outcome)).await;
                if let Some(wake) = wake {
                    wake();
                }
            });
            changed = true;
        } else if open && self.flight.is_none() && !self.loaded && !self.load_failed {
            let (tx, rx) = bounded(1);
            self.flight = Some(rx);
            let backend = backend.clone();
            let wake = wake.cloned();
            platform::spawn(async move {
                let result = Owner::Config
                    .read(&backend)
                    .await
                    .map_err(|err| err.to_string());
                let _ = tx.send(Reply::Loaded(result)).await;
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
        if !self.loaded || self.load_failed {
            return;
        }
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
        if !self.loaded || self.load_failed {
            return;
        }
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
        let mut keyed: Vec<(&ProviderModel, String, String)> = provider
            .models
            .iter()
            .map(|m| (m, m.name.to_lowercase(), m.id.to_lowercase()))
            .collect();
        keyed.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.2.cmp(&b.2)));
        let interactive = self.loaded && !self.load_failed;
        let total = keyed.len();
        let visible_count = keyed
            .iter()
            .filter(|(m, _, _)| !self.is_hidden(&m.provider_id, &m.id))
            .count();
        let query = self.search.text.trim().to_lowercase();
        let filtered: Vec<&ProviderModel> = if query.is_empty() {
            keyed.iter().map(|(m, _, _)| *m).collect()
        } else {
            keyed
                .iter()
                .filter(|(_, name, id)| name.contains(&query) || id.contains(&query))
                .map(|(m, _, _)| *m)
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
        let info_btn = info_trigger::tip(
            &title,
            t("settings.providers.modelVisibility.subtitle"),
            self.info_open,
            move |s: &mut S| {
                let vis = &mut access(s).visibility;
                vis.info_open = !vis.info_open;
            },
        )
        .key("provider-model-visibility-info");
        let search_input = SearchField::boxed(
            layout::hinted_field(
                &self.search,
                t("settings.providers.modelVisibility.search.placeholder"),
            )
            .label(t("settings.providers.modelVisibility.search.label"))
            .input_mode(rune::InputMode::Search)
            .autofill(rune::Autofill::Off)
            .on_edit(move |s: &mut S| &mut access(s).visibility.search)
            .on_key(move |s: &mut S, event, tx| {
                if event.key == rune::Key::Escape
                    && event.mods == rune::Mods::default()
                    && !access(s).visibility.search.text.is_empty()
                {
                    if !tx.key_repeat() {
                        access(s).visibility.search = TextEdit::new("");
                        tx.focus("provider-model-visibility-search", tx.focus_visible());
                    }
                    return true;
                }
                false
            }),
            "provider-model-visibility-search",
        )
        .clear_button(
            !self.search.text.is_empty(),
            t("sessionList.status.clear"),
            move |s: &mut S, tx| {
                access(s).visibility.search = TextEdit::new("");
                tx.focus("provider-model-visibility-search", tx.focus_visible());
            },
        )
        .build();
        let count_text = t("settings.providers.modelVisibility.count.visible")
            .replace("{visible}", &visible_count.to_string())
            .replace("{total}", &total.to_string());
        let all_models: std::sync::Arc<[ProviderModel]> = provider.models.as_slice().into();
        let all_models_show = std::sync::Arc::clone(&all_models);
        let show_all_btn = chrome::secondary_action(
            t("settings.providers.modelVisibility.actions.showAll"),
            total == 0 || !interactive,
            move |s: &mut S| access(s).visibility.set_all_visible(&all_models_show, true),
        )
        .key("provider-model-visibility-show-all");
        let hide_all_btn = chrome::secondary_action(
            t("settings.providers.modelVisibility.actions.hideAll"),
            total == 0 || !interactive,
            move |s: &mut S| access(s).visibility.set_all_visible(&all_models, false),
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

        if self.load_failed {
            section = section.child(
                layout::action_row()
                    .child(rune_theme_codenomad::feedback::inline_error(t(
                        "rune.connect_error",
                    )))
                    .child(
                        layout::button(
                            t("sessionList.loadError.retry"),
                            false,
                            move |s: &mut S| {
                                access(s).visibility.retry_load();
                            },
                        )
                        .key("provider-model-visibility-retry"),
                    ),
            );
        } else if !self.loaded {
            section = section.child(
                text(t("rune.loading"))
                    .text_role(TextRole::Small)
                    .role("status"),
            );
        }

        if self.save_failed {
            section = section.child(rune_theme_codenomad::feedback::inline_error(t(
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
                    model.id.as_str()
                } else {
                    model.name.as_str()
                };
                chrome::model_visibility_row(
                    display_name,
                    &model.id,
                    checked,
                    !interactive,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visibility_blocks_writes_before_load_and_rolls_back_on_save_failure() {
        let mut vis = Visibility::default();
        vis.open("openai".into());

        // Clicking before initial config load completes must NOT queue a destructive patch.
        vis.toggle_model("openai", "gpt-4o");
        assert!(vis.pending_patch.is_none());
        assert!(vis.hidden.is_empty());

        // Load error must NOT mark loaded or permit writes.
        vis.loaded = false;
        vis.load_failed = true;
        vis.toggle_model("openai", "gpt-4o");
        assert!(vis.pending_patch.is_none());

        // Successful load populates confirmed and optimistic state.
        let doc = json!({
            "settings": {
                "modelVisibility": {
                    "openai": { "hiddenModelIds": ["gpt-3.5"] }
                }
            }
        });
        vis.apply_config(&doc);
        assert!(vis.loaded);
        assert!(!vis.load_failed);
        assert!(vis.is_hidden("openai", "gpt-3.5"));

        // Optimistic toggle followed by failed save must roll back to confirmed state.
        vis.toggle_model("openai", "gpt-4o");
        assert!(vis.is_hidden("openai", "gpt-4o"));
        assert!(vis.pending_patch.is_some());
        vis.rollback_failed_save();
        assert!(vis.save_failed);
        assert!(vis.pending_patch.is_none());
        assert!(!vis.is_hidden("openai", "gpt-4o"));
        assert!(vis.is_hidden("openai", "gpt-3.5"));
    }

    #[test]
    fn concurrent_toggle_during_inflight_save_is_preserved_across_confirmation() {
        let mut vis = Visibility::default();
        vis.open("openai".into());
        vis.apply_config(&json!({ "settings": { "modelVisibility": {} } }));

        // Toggle 1 starts an in-flight save for ["gpt-4o"].
        vis.toggle_model("openai", "gpt-4o");
        let _dispatched = vis.pending_patch.take();
        vis.saving = true;

        // While PATCH #1 is in flight, user toggles gpt-5 (queued in pending_patch).
        vis.toggle_model("openai", "gpt-5");
        assert!(vis.is_hidden("openai", "gpt-4o"));
        assert!(vis.is_hidden("openai", "gpt-5"));

        // PATCH #1 confirms with only ["gpt-4o"]. Queued gpt-5 must survive in optimistic state.
        vis.apply_config(&json!({
            "settings": { "modelVisibility": { "openai": { "hiddenModelIds": ["gpt-4o"] } } }
        }));
        assert!(
            vis.is_hidden("openai", "gpt-5"),
            "queued toggle for gpt-5 must not be clobbered by earlier patch confirmation"
        );

        // A third toggle while pending_patch is still queued must keep all three models.
        vis.toggle_model("openai", "o3");
        assert_eq!(
            vis.pending_patch
                .as_ref()
                .and_then(|p| p.get("openai"))
                .cloned(),
            Some(vec!["gpt-4o".into(), "gpt-5".into(), "o3".into()])
        );

        // Cross-provider edit queued while PATCH #1 confirms must survive alongside confirmed state.
        vis.pending_patch = Some(BTreeMap::from([(
            "anthropic".to_owned(),
            vec!["claude-4".to_owned()],
        )]));
        vis.apply_config(&json!({
            "settings": { "modelVisibility": { "openai": { "hiddenModelIds": ["gpt-4o"] } } }
        }));
        assert!(vis.is_hidden("openai", "gpt-4o"));
        assert!(vis.is_hidden("anthropic", "claude-4"));

        // Un-hiding the last model (empty Vec) while earlier hide confirms must stay un-hidden.
        vis.pending_patch = Some(BTreeMap::from([("openai".to_owned(), Vec::new())]));
        vis.apply_config(&json!({
            "settings": { "modelVisibility": { "openai": { "hiddenModelIds": ["gpt-4o"] } } }
        }));
        assert!(!vis.is_hidden("openai", "gpt-4o"));
    }

    #[test]
    fn closing_visibility_flushes_pending_patch_and_drains_inflight_save() {
        use crate::files::test_http::Http;
        use std::time::{Duration, Instant};

        platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.workspace = "ws1".into();
            backend.session = "ses1".into();
            let target = Target {
                backend,
                workspace: "ws1".into(),
                session: Some("ses1".into()),
                owned_tab: false,
                revision: 0,
                mission_catalog: 0,
                location_epoch: 0,
                observed: None,
                observed_location_revision: 0,
                observed_upstream_healthy: true,
                authority: 0,
                native_authority: 0,
                online: true,
                native_online: true,
                stats: [0; 2],
                stats_status: None,
                integrations: 0,
                integrations_session: 0,
            };

            let mut vis = Visibility::default();
            vis.open("openai".into());
            vis.owner = Some(target.backend().client_id.clone());
            vis.apply_config(&json!({ "settings": { "modelVisibility": {} } }));

            // User toggles a model and immediately clicks Back/Escape.
            vis.toggle_model("openai", "gpt-4o");
            vis.close();
            assert!(!vis.is_open());

            // Poll must still dispatch the queued PATCH even though the sub-view is closed.
            assert!(
                vis.poll(Some(&target), None),
                "poll should dispatch queued patch after close"
            );
            assert!(vis.saving);
            assert!(vis.pending_patch.is_none());

            let req = http.accept().await;
            assert!(
                req.header.starts_with("PATCH /api/storage/config/ui "),
                "unexpected request: {}",
                req.header
            );
            assert_eq!(
                req.body["settings"]["modelVisibility"]["openai"]["hiddenModelIds"],
                json!(["gpt-4o"])
            );
            req.reply(
                200,
                json!({
                    "settings": { "modelVisibility": { "openai": { "hiddenModelIds": ["gpt-4o"] } } }
                }),
            )
            .await;

            // Poll drains the in-flight save reply while closed.
            let deadline = Instant::now() + Duration::from_secs(2);
            while vis.flight.is_some() {
                assert!(Instant::now() < deadline, "timed out draining save reply");
                if !vis.poll(Some(&target), None) {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            assert!(!vis.saving);
            assert!(vis.confirmed_hidden["openai"].contains("gpt-4o"));
            assert!(
                !vis.poll(Some(&target), None),
                "idle closed visibility should stop polling once flushed"
            );
        });
    }
}
