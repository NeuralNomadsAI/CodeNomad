//! Reviewed OpenCode integration catalog (`opencode/integrations/catalog.ts`,
//! `contract.ts`, `recognition.ts`) consumed by `POST /api/workspaces/:id/plugin-sources`
//! for `global-only` and cross-spec/runtime `duplicate` enforcement.

mod fetch;
mod parse;
mod persist;

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, Notify};

#[cfg(test)]
pub(crate) use parse::parse_catalog_value;
pub(crate) use parse::{valid_integration_id, valid_range};

use self::{
    fetch::{ListTag, run_refresh},
    persist::load_persisted,
};
use super::spec::registry_package_name;

pub(crate) const INTEGRATION_CATALOG_RELEASES_URL: &str =
    "https://api.github.com/repos/NeuralNomadsAI/opencode-integrations/releases?per_page=100";
pub(super) const INTEGRATION_CATALOG_CACHE_MS: u64 = 30_000;
pub(super) const INTEGRATION_CATALOG_MAX_BYTES: usize = 256 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum CatalogAvailability {
    Fresh,
    Stale,
    Unavailable,
}

#[derive(Clone, Debug)]
pub(crate) struct IntegrationCatalogView {
    pub(crate) state: CatalogAvailability,
    pub(crate) fetched_at: Option<String>,
    pub(crate) catalog: IntegrationCatalog,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct IntegrationCatalog {
    pub(crate) integrations: Vec<IntegrationCatalogEntry>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IntegrationCatalogApp {
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) versions: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IntegrationCatalogEntry {
    pub(crate) id: String,
    pub(crate) family: String,
    pub(crate) package: String,
    #[serde(default)]
    pub(crate) range: String,
    #[serde(default)]
    pub(crate) display_name: String,
    pub(crate) plugin: String,
    pub(crate) rpc: String,
    #[serde(default)]
    pub(crate) summary: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) app: IntegrationCatalogApp,
    #[serde(default)]
    pub(crate) docs: String,
    #[serde(default)]
    pub(crate) status: String,
    #[serde(default)]
    pub(crate) sources: Option<IntegrationCatalogSources>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct IntegrationCatalogSources {
    #[serde(default)]
    pub(crate) git: Vec<String>,
}

#[derive(Clone)]
pub(super) struct KnownCatalog {
    pub(super) catalog: IntegrationCatalog,
    /// Full validated `catalog.json` document persisted verbatim so both Rust and TS reload it identically.
    pub(super) raw_document: Value,
    pub(super) fetched_at: String,
    pub(super) revision: String,
}

#[derive(Clone)]
pub(super) struct Attempt {
    pub(super) at_ms: u64,
    pub(super) ok: bool,
    pub(super) until_ms: Option<u64>,
}

#[derive(Default)]
pub(super) struct CatalogState {
    loaded: bool,
    pub(super) known: Option<KnownCatalog>,
    pub(super) attempt: Option<Attempt>,
    pub(super) list_tag: Option<ListTag>,
    releases_url: Option<String>,
    /// Detached in-flight refresh task; held until download + persistence finish so dropping a caller
    /// never lets a second refresh race an older disk write.
    pub(super) refreshing: Option<Arc<Notify>>,
}

impl CatalogState {
    fn view(&self) -> IntegrationCatalogView {
        let Some(ref known) = self.known else {
            return IntegrationCatalogView {
                state: CatalogAvailability::Unavailable,
                fetched_at: None,
                catalog: IntegrationCatalog::default(),
            };
        };
        let state = if self.attempt.as_ref().is_some_and(|a| a.ok) {
            CatalogAvailability::Fresh
        } else {
            CatalogAvailability::Stale
        };
        IntegrationCatalogView { state, fetched_at: Some(known.fetched_at.clone()), catalog: known.catalog.clone() }
    }
}

pub(crate) struct CatalogSource {
    state_file: Option<PathBuf>,
    state: Arc<Mutex<CatalogState>>,
    events: std::sync::Weak<crate::events::Hub>,
}

impl CatalogSource {
    pub(crate) fn new(state_file: Option<PathBuf>, events: std::sync::Weak<crate::events::Hub>) -> Self {
        let releases_url = if crate::bench::isolated_opencode() {
            crate::bench::releases_fixture()
                .and_then(|origin| origin.join("integration-catalog/releases").ok())
                .map(Into::into)
        } else if cfg!(test) {
            None
        } else {
            Some(INTEGRATION_CATALOG_RELEASES_URL.to_owned())
        };
        Self { state_file, state: Arc::new(Mutex::new(CatalogState { releases_url, ..Default::default() })), events }
    }

    #[cfg(test)]
    pub(crate) async fn set_releases_url(&self, url: Option<String>) {
        let mut st = self.state.lock().await;
        st.releases_url = url;
        st.attempt = None;
        st.list_tag = None;
    }

    #[cfg(test)]
    pub(crate) async fn seed_for_test(&self, catalog: IntegrationCatalog) {
        self.seed_view_for_test(CatalogAvailability::Fresh, Some(crate::shared::time::now_rfc3339_millis()), catalog)
            .await;
    }

    #[cfg(test)]
    pub(crate) async fn seed_view_for_test(
        &self,
        state: CatalogAvailability,
        fetched_at: Option<String>,
        catalog: IntegrationCatalog,
    ) {
        let mut st = self.state.lock().await;
        st.loaded = true;
        st.releases_url = None;
        match state {
            CatalogAvailability::Unavailable => {
                st.known = None;
                st.attempt = Some(Attempt { at_ms: now_ms(), ok: false, until_ms: None });
            }
            CatalogAvailability::Fresh | CatalogAvailability::Stale => {
                st.known = Some(KnownCatalog {
                    catalog,
                    raw_document: serde_json::json!({ "schemaVersion": 1, "integrations": [] }),
                    fetched_at: fetched_at.unwrap_or_else(crate::shared::time::now_rfc3339_millis),
                    revision: "catalog-v1#1@2026-01-01T00:00:00Z".to_owned(),
                });
                st.attempt = Some(Attempt { at_ms: now_ms(), ok: state == CatalogAvailability::Fresh, until_ms: None });
            }
        }
    }

    pub(crate) async fn read(&self) -> IntegrationCatalog {
        self.read_view(true).await.catalog
    }

    pub(crate) async fn read_view(&self, refresh: bool) -> IntegrationCatalogView {
        self.view(refresh, false).await
    }

    pub(crate) async fn display_view(&self) -> IntegrationCatalogView {
        self.view(true, true).await
    }

    async fn view(&self, refresh: bool, reuse_known: bool) -> IntegrationCatalogView {
        if crate::bench::isolated_opencode() {
            crate::host::log_file::log(crate::host::log_file::Level::Trace, "integration-catalog", "read");
        }
        self.ensure_loaded().await;
        if !refresh {
            return self.state.lock().await.view();
        }
        let now = now_ms();
        let waiter = {
            let mut st = self.state.lock().await;
            let fresh = st.attempt.as_ref().is_some_and(|a| {
                now < a.at_ms.saturating_add(INTEGRATION_CATALOG_CACHE_MS).max(a.until_ms.unwrap_or(0))
            });
            let Some(url) = st.releases_url.clone() else {
                return st.view();
            };
            if fresh {
                return st.view();
            }
            let waiter = if let Some(notify) = st.refreshing.clone() {
                notify
            } else {
                let notify = Arc::new(Notify::new());
                st.refreshing = Some(notify.clone());
                let state = self.state.clone();
                let state_file = self.state_file.clone();
                let known_rev = st.known.as_ref().map(|k| k.revision.clone());
                let list_etag = st.list_tag.as_ref().map(|t| t.etag.clone());
                let list_release = st.list_tag.as_ref().and_then(|t| t.release.clone());
                let notify_done = notify.clone();
                let events = self.events.clone();
                tokio::spawn(async move {
                    run_refresh(state, state_file, url, known_rev, list_etag, list_release, notify_done, events).await;
                });
                notify
            };
            if reuse_known && st.known.is_some() {
                return st.view();
            }
            waiter
        };
        let notified = waiter.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        let still_running = {
            let st = self.state.lock().await;
            st.refreshing.as_ref().is_some_and(|cur| Arc::ptr_eq(cur, &waiter))
        };
        if still_running {
            notified.await;
        }
        self.state.lock().await.view()
    }

    async fn ensure_loaded(&self) {
        {
            let st = self.state.lock().await;
            if st.loaded {
                return;
            }
        }
        let loaded = match &self.state_file {
            Some(path) => {
                let path = path.clone();
                tokio::task::spawn_blocking(move || load_persisted(&path)).await.ok().flatten()
            }
            None => None,
        };
        let mut st = self.state.lock().await;
        if !st.loaded {
            st.loaded = true;
            if st.known.is_none() {
                st.known = loaded;
            }
        }
    }
}

/// Catalog integrations a source spec designates by registry package name (way 1) or Git prefix (way 3)
/// (`integrationsForSpec` in `opencode/integrations/recognition.ts`).
pub(crate) fn integrations_for_spec<'a>(
    catalog: &'a IntegrationCatalog,
    spec: &str,
) -> Vec<&'a IntegrationCatalogEntry> {
    let pkg = registry_package_name(spec);
    catalog
        .integrations
        .iter()
        .filter(|entry| {
            pkg.as_deref() == Some(entry.package.as_str())
                || entry.sources.as_ref().is_some_and(|s| s.git.iter().any(|prefix| spec.starts_with(prefix.as_str())))
        })
        .collect()
}

pub(super) fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}
