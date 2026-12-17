//! Per-provider model visibility manager, mirroring Solid `ProviderModelVisibilityManager`.

mod sync;
#[cfg(test)]
mod tests;
mod view;

use super::Target;
use codenomad_client::{
    Receiver,
    settings::{PatchOutcome, provider_auth::ProviderModel},
};
use rune::TextEdit;
use serde_json::Value;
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
}
