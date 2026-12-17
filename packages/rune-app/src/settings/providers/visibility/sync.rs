use super::{super::Target, Reply, Visibility};
use crate::platform;
use codenomad_client::{
    TryRecvError, bounded,
    settings::{Owner, PatchOutcome},
};
use rune::Waker;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

impl Visibility {
    pub(super) fn apply_config(&mut self, doc: &Value) {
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

    pub(super) fn begin_save(&mut self) -> Value {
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

    pub(super) fn rollback_failed_save(&mut self) {
        self.saving = false;
        self.save_failed = true;
        #[cfg(target_arch = "wasm32")]
        self.remember_unconfirmed();
        #[cfg(not(target_arch = "wasm32"))]
        self.submitted.clear();
    }

    pub(super) fn retry_load(&mut self) {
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
}
