//! Per-provider model visibility manager, mirroring Solid `ProviderModelVisibilityManager`.
use super::{Catalog, Target};
use crate::{platform, strings::t};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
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
    Loaded(Option<Value>),
    Saved(PatchOutcome),
}

// Only retain explicit choices: a fresh read may change other models of the same provider.
type Edits = BTreeMap<String, BTreeMap<String, bool>>;

#[derive(Default)]
pub(in crate::settings) struct Visibility {
    pub(super) provider_id: Option<String>,
    pub(super) search: TextEdit,
    pub(super) info_open: bool,
    loaded: bool,
    load_failed: bool,
    owner: Option<String>,
    revision: Option<u64>,
    confirmed_hidden: BTreeMap<String, BTreeSet<String>>,
    submitted: Edits,
    pending: Edits,
    #[cfg(target_arch = "wasm32")]
    failed: Edits,
    flight: Option<Receiver<Reply>>,
    saving: bool,
    unconfirmed_owner: Option<String>,
    save_failed: bool,
}

impl Visibility {
    fn has_edits(&self) -> bool {
        !self.submitted.is_empty() || !self.pending.is_empty()
    }

    pub(in crate::settings) fn has_unresolved_write(&self) -> bool {
        #[cfg(target_arch = "wasm32")]
        if !self.failed.is_empty() {
            return true;
        }
        self.has_edits() || self.unconfirmed_owner.is_some() || self.save_failed
    }

    pub(in crate::settings) fn draining(&self, target: Option<&Target>) -> bool {
        self.has_edits()
            && !self.load_failed
            && target.is_some_and(|t| self.owner.as_ref() == Some(&t.backend().client_id))
    }

    pub(super) fn is_open(&self) -> bool {
        self.provider_id.is_some()
    }

    #[cfg(target_arch = "wasm32")]
    pub(in crate::settings) fn can_retry_close(&self, target: Option<&Target>) -> bool {
        target.is_some_and(|t| self.owner.as_ref() == Some(&t.backend().client_id))
            && (self.has_edits() || !self.failed.is_empty())
    }

    #[cfg(target_arch = "wasm32")]
    pub(in crate::settings) fn retry_close(&mut self) {
        if self.saving {
            return;
        }
        self.remember_unconfirmed();
        // A later click takes precedence over either an uncertain or a refused edit.
        for (pid, edits) in std::mem::take(&mut self.pending) {
            self.failed.entry(pid).or_default().extend(edits);
        }
        self.pending = std::mem::take(&mut self.failed);
        self.retry_load();
    }

    #[cfg(target_arch = "wasm32")]
    fn remember_unconfirmed(&mut self) {
        for (pid, edits) in std::mem::take(&mut self.submitted) {
            self.failed.entry(pid).or_default().extend(edits);
        }
    }

    pub(in crate::settings) fn invalidate(&mut self) {
        self.revision = None;
    }

    pub(super) fn open(&mut self, provider_id: String) {
        self.provider_id = Some(provider_id);
        self.search = TextEdit::default();
        self.info_open = false;
        self.save_failed = false;
        self.invalidate();
        self.loaded = false;
        self.load_failed = false;
    }

    pub(super) fn close(&mut self) {
        self.provider_id = None;
        self.search = TextEdit::default();
        self.info_open = false;
    }

    pub(super) fn suspend(&mut self) {
        self.close();
        self.invalidate();
        self.loaded = false;
        #[cfg(target_arch = "wasm32")]
        if !self.failed.is_empty() {
            return;
        }
        if !self.has_edits() {
            self.flight = None;
            self.owner = None;
            self.confirmed_hidden.clear();
        }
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
        #[cfg(target_arch = "wasm32")]
        let submitted = {
            self.remember_unconfirmed();
            self.save_failed = false;
            &mut self.failed
        };
        #[cfg(not(target_arch = "wasm32"))]
        let mut submitted = std::mem::take(&mut self.submitted);
        submitted.retain(|pid, edits| {
            let pending = self.pending.get(pid);
            let confirmed = self.confirmed_hidden.get(pid);
            edits.retain(|id, hidden| {
                !pending.is_some_and(|next| next.contains_key(id))
                    && confirmed.is_some_and(|ids| ids.contains(id)) != *hidden
            });
            !edits.is_empty()
        });
        self.save_failed |= !submitted.is_empty();
        #[cfg(target_arch = "wasm32")]
        self.pending.retain(|pid, edits| {
            let confirmed = self.confirmed_hidden.get(pid);
            edits.retain(|id, hidden| confirmed.is_some_and(|ids| ids.contains(id)) != *hidden);
            !edits.is_empty()
        });
        self.loaded = true;
        self.load_failed = false;
    }

    fn begin_save(&mut self) -> Value {
        self.saving = true;
        self.submitted = std::mem::take(&mut self.pending);
        // Closing can invalidate the reply, so retire superseded retries at dispatch.
        #[cfg(target_arch = "wasm32")]
        self.failed.retain(|pid, failed| {
            if let Some(newer) = self.submitted.get(pid) {
                failed.retain(|id, _| !newer.contains_key(id));
            }
            !failed.is_empty()
        });
        let mut visibility_map = Map::new();
        for (pid, edits) in &self.submitted {
            let mut ids = self.confirmed_hidden.get(pid).cloned().unwrap_or_default();
            for (id, hidden) in edits {
                if *hidden {
                    ids.insert(id.clone());
                } else {
                    ids.remove(id);
                }
            }
            visibility_map.insert(pid.clone(), json!({ "hiddenModelIds": ids }));
        }
        json!({ "settings": { "modelVisibility": visibility_map } })
    }

    fn rollback_failed_save(&mut self) {
        self.saving = false;
        self.save_failed = true;
        #[cfg(target_arch = "wasm32")]
        self.remember_unconfirmed();
        #[cfg(not(target_arch = "wasm32"))]
        self.submitted.clear();
    }

    fn retry_load(&mut self) {
        self.load_failed = false;
        self.save_failed = false;
        self.loaded = false;
        self.flight = None;
        self.saving = false;
    }

    pub(in crate::settings) fn poll(
        &mut self,
        target: Option<&Target>,
        wake: Option<&Waker>,
    ) -> bool {
        let Some(target) = target else {
            return false;
        };
        let open = self.provider_id.is_some();
        if !open && self.flight.is_none() && !self.has_edits() {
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
            self.pending.clear();
            self.submitted.clear();
            #[cfg(target_arch = "wasm32")]
            self.failed.clear();
            self.confirmed_hidden.clear();
            changed = true;
        }
        let stale = self.revision != Some(target.revision());
        if stale && (self.loaded || self.load_failed) {
            self.loaded = false;
            self.load_failed = false;
            changed = true;
        }
        if let Some(rx) = &self.flight {
            let reply = match rx.try_recv() {
                Ok(reply) => reply,
                Err(TryRecvError::Empty) => return changed,
                Err(TryRecvError::Closed) if self.saving => Reply::Saved(PatchOutcome::Uncertain),
                Err(TryRecvError::Closed) => Reply::Loaded(None),
            };
            self.flight = None;
            self.saving = false;
            changed = true;
            match reply {
                Reply::Loaded(_) if stale => {}
                Reply::Loaded(Some(doc)) | Reply::Saved(PatchOutcome::Applied(doc)) => {
                    if matches!(self.unconfirmed_owner.as_deref(), Some(u) if u.is_empty() || u == owner)
                    {
                        self.unconfirmed_owner = None;
                    }
                    if stale {
                        self.submitted.clear();
                    } else {
                        self.apply_config(&doc);
                    }
                }
                Reply::Loaded(None) => self.load_failed = true,
                Reply::Saved(PatchOutcome::Rejected) => self.rollback_failed_save(),
                Reply::Saved(PatchOutcome::Uncertain) => {
                    self.unconfirmed_owner = Some(owner.to_owned());
                    self.loaded = false;
                }
            }
        }
        if self.loaded && !self.pending.is_empty() {
            let patch = self.begin_save();
            let (tx, rx) = bounded(1);
            self.flight = Some(rx);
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
        } else if (open || self.has_edits()) && !self.loaded && !self.load_failed {
            let (tx, rx) = bounded(1);
            self.flight = Some(rx);
            self.revision = Some(target.revision());
            let backend = backend.clone();
            let wake = wake.cloned();
            platform::spawn(async move {
                let result = Owner::Config.read(&backend).await.ok();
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
        [&self.pending, &self.submitted]
            .into_iter()
            .find_map(|edits| edits.get(provider_id)?.get(model_id).copied())
            .unwrap_or_else(|| {
                self.confirmed_hidden
                    .get(provider_id)
                    .is_some_and(|ids| ids.contains(model_id))
            })
    }

    fn toggle_model(&mut self, provider_id: &str, model_id: &str) {
        if !self.loaded || self.load_failed {
            return;
        }
        self.save_failed = false;
        let hidden = !self.is_hidden(provider_id, model_id);
        self.pending
            .entry(provider_id.to_owned())
            .or_default()
            .insert(model_id.to_owned(), hidden);
    }

    fn set_all_visible(&mut self, models: &[ProviderModel], visible: bool) {
        if !self.loaded || self.load_failed {
            return;
        }
        self.save_failed = false;
        for model in models {
            self.pending
                .entry(model.provider_id.clone())
                .or_default()
                .insert(model.id.clone(), !visible);
        }
    }

    pub(super) fn view<S: 'static>(
        &self,
        provider: &ListedProvider,
        access: fn(&mut S) -> &mut Catalog,
    ) -> El {
        let shared = provider
            .models
            .windows(2)
            .any(|pair| pair[0].provider_id != pair[1].provider_id);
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
                .filter(|(m, name, id)| {
                    name.contains(&query)
                        || id.contains(&query)
                        || shared && m.provider_id.to_lowercase().contains(&query)
                })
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
                let qualified = shared.then(|| format!("{pid}/{mid}"));
                let key = format!("provider-model-row-{}:{pid}:{mid}", pid.len());
                chrome::model_visibility_row(
                    display_name,
                    qualified.as_deref().unwrap_or(&model.id),
                    checked,
                    !interactive,
                    index == 0,
                    move |s: &mut S| access(s).visibility.toggle_model(&pid, &mid),
                )
                .key(key)
            });
            section = section.child(chrome::model_visibility_list(&list_label, rows));
        }

        section
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::test_http::{Http, wait};

    async fn loaded_visibility(http: &Http, target: &Target) -> Visibility {
        let mut vis = Visibility::default();
        vis.open("demo".into());
        vis.poll(Some(target), None);
        let read = http.accept().await;
        assert!(read.header.starts_with("GET "));
        assert!(
            read.header
                .contains("/api/storage/config/ui?authoritative=1 ")
        );
        read.reply(200, json!({"settings":{}})).await;
        settle_read(&mut vis, target).await;
        vis
    }

    async fn settle_read(vis: &mut Visibility, target: &Target) {
        wait(async {
            while !vis.loaded && !vis.load_failed {
                vis.poll(Some(target), None);
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(vis.loaded);
    }

    async fn settle_flight(vis: &mut Visibility, target: &Target) {
        wait(async {
            while !vis.poll(Some(target), None) {
                tokio::task::yield_now().await;
            }
        })
        .await;
    }

    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    impl Catalog {
        pub(in crate::settings) async fn audit_prefs_load_visibility(
            &mut self,
            http: &Http,
            target: &Target,
        ) {
            self.visibility = loaded_visibility(http, target).await;
        }

        pub(in crate::settings) async fn audit_prefs_hide_after_event(
            &mut self,
            http: &Http,
            prefs: &mut crate::settings::Preferences,
        ) -> Value {
            self.observe_visibility(prefs);
            let target = prefs.provider_target.as_ref().unwrap();
            let vis = &mut self.visibility;
            vis.poll(Some(target), None);
            if vis.flight.is_some() {
                let read = http.accept().await;
                assert!(read.header.starts_with(
                    "GET /api/backends/srv-studio/api/storage/config/ui?authoritative=1 "
                ));
                let doc = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["A"]}}}});
                read.reply(200, doc).await;
                settle_read(vis, target).await;
            }
            vis.toggle_model("demo", "B");
            vis.poll(Some(target), None);
            let patch = http.accept().await;
            assert!(
                patch
                    .header
                    .starts_with("PATCH /api/backends/srv-studio/api/storage/config/ui ")
            );
            patch.body
        }

        pub(in crate::settings) async fn audit_prefs_queue_visibility(
            &mut self,
            prefs: &mut crate::settings::Preferences,
        ) -> Receiver<Value> {
            use std::time::Duration;

            let http = Http::new().await;
            let target = Target::fixture(http.backend.clone(), "owned", None);
            self.audit_prefs_load_visibility(&http, &target).await;
            self.visibility.toggle_model("demo", "A");
            self.visibility.poll(Some(&target), None);
            let first = http.accept().await;
            self.visibility.toggle_model("demo", "B");
            prefs.provider_target = Some(target);
            let (sent, received) = bounded(1);
            platform::spawn(async move {
                platform::sleep(Duration::from_millis(30)).await;
                let saved = first.body.clone();
                first.reply(200, saved.clone()).await;
                let Ok(mut next) =
                    tokio::time::timeout(Duration::from_secs(3), http.accept()).await
                else {
                    return;
                };
                if next.header.starts_with("GET ") {
                    next.reply(200, saved).await;
                    next = http.accept().await;
                }
                assert!(next.header.starts_with("PATCH /api/storage/config/ui "));
                let body = next.body.clone();
                let _ = sent.send(body.clone()).await;
                next.reply(200, body).await;
            });
            received
        }
    }

    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    #[test]
    fn audit_prefs_desktop_close_settles_second_visibility_edit_before_destroying_target() {
        use crate::settings::{Preferences, view::Window};
        use std::{cell::RefCell, rc::Rc};

        let http = platform::block_on(Http::new());
        let shared = Rc::new(RefCell::new(Preferences::default()));
        shared.borrow_mut().fixture();
        shared.borrow_mut().backend = Some(http.backend.clone());
        let mut window = Window::new(shared.clone(), Default::default());
        let received = platform::block_on(
            window
                .providers
                .audit_prefs_queue_visibility(&mut shared.borrow_mut()),
        );
        let mut warned = false;
        window.close(|_| warned = true);
        drop(window);
        let patch = received.try_recv().expect("closing lost the second edit");
        assert_eq!(
            patch["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
            json!(["A", "B"])
        );
        assert!(!warned);
        assert!(shared.borrow().provider_target.is_none());
        platform::block_on(http.quiet());
    }

    #[test]
    fn audit_prefs_reopening_visibility_preserves_edits_from_another_window() {
        platform::block_on(async {
            let http = Http::new().await;
            let target = Target::fixture(http.backend.clone(), "owned", None);
            let mut vis = loaded_visibility(&http, &target).await;
            vis.close();
            // A second window hides A before this window reopens the provider.
            vis.open("demo".into());
            vis.poll(Some(&target), None);
            if vis.flight.is_some() {
                let doc = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["A"]}}}});
                http.accept().await.reply(200, doc).await;
                settle_read(&mut vis, &target).await;
            }
            vis.toggle_model("demo", "B");
            vis.poll(Some(&target), None);
            let patch = http.accept().await;
            assert_eq!(
                patch.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
                json!(["A", "B"])
            );
        });
    }

    #[test]
    fn audit_prefs_leaving_providers_preserves_visibility_queued_behind_a_save() {
        platform::block_on(async {
            let http = Http::new().await;
            let target = Target::fixture(http.backend.clone(), "owned", None);
            let mut vis = loaded_visibility(&http, &target).await;
            vis.toggle_model("demo", "A");
            vis.poll(Some(&target), None);
            let first = http.accept().await;
            vis.toggle_model("demo", "B");
            vis.suspend();
            let saved = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["A"]}}}});
            first.reply(200, saved.clone()).await;
            vis.open("demo".into());
            settle_flight(&mut vis, &target).await;
            let next = http.accept().await;
            assert!(next.header.starts_with("GET "));
            next.reply(200, saved).await;
            settle_read(&mut vis, &target).await;
            assert!(
                vis.is_hidden("demo", "B"),
                "second edit lost on section change"
            );
            let patch = http.accept().await;
            assert_eq!(
                patch.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
                json!(["A", "B"])
            );
        });
    }

    #[test]
    fn visibility_drains_queued_edits_outside_providers_without_reopening() {
        async fn settle_hidden(catalog: &mut Catalog, target: &Target) {
            wait(async {
                while !catalog.poll_hidden(Some(target), None) {
                    tokio::task::yield_now().await;
                }
            })
            .await;
        }

        platform::block_on(async {
            let http = Http::new().await;
            let target = Target::fixture(http.backend.clone(), "owned", None);
            let mut catalog = Catalog {
                visibility: loaded_visibility(&http, &target).await,
                ..Catalog::default()
            };
            catalog.visibility.toggle_model("demo", "A");
            catalog.visibility.poll(Some(&target), None);
            let first = http.accept().await;
            catalog.visibility.toggle_model("demo", "B");
            catalog.suspend();
            let saved = first.body.clone();
            first.reply(200, saved.clone()).await;
            settle_hidden(&mut catalog, &target).await;
            let read = http.accept().await;
            assert!(read.header.starts_with("GET "));
            read.reply(200, saved).await;
            settle_hidden(&mut catalog, &target).await;
            let next = http.accept().await;
            assert_eq!(
                next.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
                json!(["A", "B"])
            );
            let saved = next.body.clone();
            next.reply(200, saved).await;
            settle_hidden(&mut catalog, &target).await;
            assert!(!catalog.visibility.has_edits());
            assert!(!catalog.visibility.is_open());
            assert!(catalog.visibility.is_hidden("demo", "B"));
        });
    }

    #[test]
    fn audit_prefs_visibility_invalidation_during_save_and_read_rebases_only_queued_edits() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut prefs = crate::settings::Preferences::default();
            prefs.backend = Some(http.backend.clone());
            prefs.provider_target = Some(Target::fixture(http.backend.clone(), "owned", None));
            let target = prefs.provider_target.as_ref().unwrap();
            let revision = target.revision();
            let mut catalog = Catalog {
                visibility: loaded_visibility(&http, target).await,
                ..Catalog::default()
            };
            catalog.visibility.toggle_model("demo", "A");
            catalog.visibility.poll(Some(target), None);
            let patch = http.accept().await;
            catalog.visibility.toggle_model("demo", "B");
            prefs.invalidate_from_sse(Owner::Config);
            catalog.observe_visibility(&mut prefs);
            let mut target = prefs.provider_target.take().unwrap();
            assert_eq!(target.revision(), revision);
            let mut vis = catalog.visibility;
            vis.poll(Some(&target), None);
            http.quiet().await;
            let saved = patch.body.clone();
            patch.reply(200, saved.clone()).await;
            settle_flight(&mut vis, &target).await;

            let read = http.accept().await;
            assert!(
                read.header
                    .starts_with("GET /api/storage/config/ui?authoritative=1 ")
            );
            for _ in 0..2 {
                target.invalidate();
                vis.poll(Some(&target), None);
            }
            http.quiet().await;
            read.reply(200, saved).await;
            settle_flight(&mut vis, &target).await;
            assert!(!vis.loaded);
            let fresh = http.accept().await;
            assert!(
                fresh
                    .header
                    .starts_with("GET /api/storage/config/ui?authoritative=1 ")
            );
            // A second window showed A and hid C while B was queued.
            let doc = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["C"]}}}});
            fresh.reply(200, doc).await;
            settle_read(&mut vis, &target).await;
            let next = http.accept().await;
            assert_eq!(
                next.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
                json!(["B", "C"])
            );
        });
    }

    async fn readback_after_lost_receipt(
        http: &Http,
        target: &Target,
        edit_again: bool,
        saved: Value,
    ) -> Visibility {
        let mut vis = loaded_visibility(http, target).await;
        vis.toggle_model("demo", "A");
        vis.poll(Some(target), None);
        let patch = http.accept().await;
        assert_eq!(
            patch.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
            json!(["A"])
        );
        if edit_again {
            vis.toggle_model("demo", "B");
        }
        drop(patch);
        settle_flight(&mut vis, target).await;
        let read = http.accept().await;
        assert!(
            read.header
                .starts_with("GET /api/storage/config/ui?authoritative=1 ")
        );
        read.reply(200, saved).await;
        settle_read(&mut vis, target).await;
        vis
    }

    #[test]
    fn audit_prefs_visibility_readback_confirms_save_after_lost_receipt() {
        platform::block_on(async {
            let http = Http::new().await;
            let target = Target::fixture(http.backend.clone(), "owned", None);
            let saved = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["A"]}}}});
            let vis = readback_after_lost_receipt(&http, &target, false, saved).await;
            assert!(vis.is_hidden("demo", "A"));
            assert!(
                !vis.save_failed,
                "confirmed change is reported as a failed save"
            );
        });
    }

    #[test]
    fn audit_prefs_visibility_readback_preserves_later_edit() {
        platform::block_on(async {
            let http = Http::new().await;
            let target = Target::fixture(http.backend.clone(), "owned", None);
            let saved = json!({"settings":{"modelVisibility":{"demo":{"hiddenModelIds":["A"]}}}});
            let vis = readback_after_lost_receipt(&http, &target, true, saved).await;
            assert!(vis.is_hidden("demo", "B"), "readback lost a newer edit");
            let next = http.accept().await;
            assert_eq!(
                next.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
                json!(["A", "B"])
            );
        });
    }

    #[test]
    fn visibility_readback_does_not_replay_an_unconfirmed_hide_with_a_later_edit() {
        platform::block_on(async {
            let http = Http::new().await;
            let target = Target::fixture(http.backend.clone(), "owned", None);
            let vis = readback_after_lost_receipt(&http, &target, true, json!({})).await;
            assert!(vis.save_failed);
            assert!(!vis.is_hidden("demo", "A"));
            let next = http.accept().await;
            assert_eq!(
                next.body["settings"]["modelVisibility"]["demo"]["hiddenModelIds"],
                json!(["B"])
            );
        });
    }

    #[test]
    fn visibility_blocks_writes_before_load_and_rolls_back_on_save_failure() {
        let mut vis = Visibility::default();
        vis.open("openai".into());

        // Clicking before initial config load completes must NOT queue a destructive patch.
        vis.toggle_model("openai", "gpt-4o");
        assert!(vis.pending.is_empty());
        assert!(!vis.is_hidden("openai", "gpt-4o"));

        // Load error must NOT mark loaded or permit writes.
        vis.loaded = false;
        vis.load_failed = true;
        vis.toggle_model("openai", "gpt-4o");
        assert!(vis.pending.is_empty());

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
        vis.begin_save();
        vis.rollback_failed_save();
        assert!(vis.save_failed);
        assert!(vis.pending.is_empty());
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
        let first = vis.begin_save();

        // While PATCH #1 is in flight, user toggles gpt-5.
        vis.toggle_model("openai", "gpt-5");
        assert!(vis.is_hidden("openai", "gpt-4o"));
        assert!(vis.is_hidden("openai", "gpt-5"));

        // PATCH #1 confirms with only ["gpt-4o"]. Queued gpt-5 must survive in optimistic state.
        vis.apply_config(&first);
        assert!(
            vis.is_hidden("openai", "gpt-5"),
            "queued toggle for gpt-5 must not be clobbered by earlier patch confirmation"
        );

        // A third toggle must keep all three models.
        vis.toggle_model("openai", "o3");
        let second = vis.begin_save();
        assert_eq!(
            second["settings"]["modelVisibility"]["openai"]["hiddenModelIds"],
            json!(["gpt-4o", "gpt-5", "o3"])
        );

        // Cross-provider edit queued while PATCH #2 confirms must survive alongside confirmed state.
        vis.toggle_model("anthropic", "claude-4");
        vis.apply_config(&second);
        assert!(vis.is_hidden("openai", "gpt-4o"));
        assert!(vis.is_hidden("anthropic", "claude-4"));

        // Showing the last model while an earlier hide confirms must send an empty list.
        let third = vis.begin_save();
        vis.toggle_model("anthropic", "claude-4");
        vis.apply_config(&third);
        assert!(!vis.is_hidden("anthropic", "claude-4"));
        assert_eq!(
            vis.begin_save()["settings"]["modelVisibility"]["anthropic"]["hiddenModelIds"],
            json!([])
        );
    }

    #[test]
    fn closing_visibility_flushes_pending_patch_and_drains_inflight_save() {
        platform::block_on(async {
            let http = Http::new().await;
            let target = Target::fixture(http.backend.clone(), "owned", Some("session"));
            let mut vis = loaded_visibility(&http, &target).await;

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
            assert!(vis.pending.is_empty());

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
            settle_flight(&mut vis, &target).await;
            assert!(!vis.saving);
            assert!(vis.confirmed_hidden["openai"].contains("gpt-4o"));
            assert!(
                !vis.poll(Some(&target), None),
                "idle closed visibility should stop polling once flushed"
            );
        });
    }
}
