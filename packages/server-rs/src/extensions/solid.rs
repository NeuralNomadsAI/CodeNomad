//! Read-only inventory of Solid packages for Rune's explicit continuity flow.

use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::BTreeMap;

use super::{Failure, Manifest, STORE_LIMIT, UNAVAILABLE, digest, valid_fields};
use crate::{App, storage};

#[derive(Serialize)]
pub(super) struct Summary {
    pub id: String,
    name: String,
    version: String,
    repository: String,
    pub digest: String,
}

impl Summary {
    pub(super) fn matches(&self, manifest: &Manifest) -> bool {
        self.id == manifest.id
            && self.repository.trim_end_matches('/').eq_ignore_ascii_case(manifest.repository.trim_end_matches('/'))
    }
}

pub(super) fn inventory(app: &App) -> Result<Vec<Summary>, Failure> {
    #[derive(Deserialize)]
    struct Store {
        version: u8,
        records: Vec<Stored>,
    }
    #[derive(Deserialize)]
    struct Stored {
        manifest: Manifest,
        digest: String,
    }

    let mut installed = BTreeMap::new();
    // Solid on the TS backend and Solid on the Rust backend each own their file.
    for path in ["panel-extensions.json", "panel-extensions/installed.json"] {
        let doc = storage::read_bounded(&app.data.join(path), json!({"version":1,"records":[]}), STORE_LIMIT)
            .map_err(|_| UNAVAILABLE)?;
        let store: Store = serde_json::from_value(doc).map_err(|_| UNAVAILABLE)?;
        if store.version != 1 || store.records.len() > 32 {
            return Err(UNAVAILABLE);
        }
        let mut ids = std::collections::HashSet::new();
        for Stored { manifest, digest: exact } in store.records {
            // Metadata only: Solid's HTML and grants never feed the Rune runtime.
            if !valid_fields(&manifest) || !digest(&exact) || !ids.insert(manifest.id.clone()) {
                return Err(UNAVAILABLE);
            }
            let Manifest { id, name, version, repository, .. } = manifest;
            installed.insert(id.clone(), Summary { id, name, version, repository, digest: exact });
        }
    }
    Ok(installed.into_values().collect())
}
