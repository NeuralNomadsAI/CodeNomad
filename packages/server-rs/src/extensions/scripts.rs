//! Panel scripts: right-panel extensions written in JavaScript/TypeScript (PsychoScript) for
//! the Rune application. A package is a ZIP of `manifest.json` and its script modules (`init.js`,
//! `init.ts`, `init.jsx`, or `init.tsx` plus helper `.js`/`.ts`/`.jsx`/`.tsx`/`.json` files, and with
//! `opencode.agents` the OpenCode agents and skills it adds under `opencode/`); the
//! application runs the modules and reaches this backend through `call`, which answers only the
//! methods of the package's own permissions. Their store is apart from the HTML panel extensions'.

mod call;
mod capabilities;
mod catalog;
mod package;
mod store;

use std::collections::BTreeMap;

use axum::{
    Extension,
    extract::{Path, Query, Request, State},
    http::Method,
    response::Response,
};
use serde::Deserialize;
use serde_json::{Value, json};

use self::{
    catalog::{CATALOG, CatalogueSource, RELEASES},
    package::{decode, parse},
    store::{read_cached, with_granted},
};
use super::{CONFLICT, DISABLED, INVALID, MISSING, ZIP_LIMIT, digest, payload, response};
use crate::{Shared, auth::Principal, unavailable};

pub(crate) use call::strip_host_loopback_endpoints;
pub(super) use call::{CALL_TIMEOUT, Call, valid_integration_id};
pub(super) use package::{
    AGENTS, MANIFEST, MODULES, Record, is_module_name, is_opencode_file, runnable, valid_files, valid_manifest,
};
pub(super) use store::{
    BUSY, follow, granted_check, granted_permission, installed, read, save, store_async, with_store_lock,
};
pub(crate) use store::{agent_files, follow_integrations};
#[cfg(test)]
pub(super) use store::{merge_follow_active_ids, store};

const REQUEST_LIMIT: usize = ZIP_LIMIT.div_ceil(3) * 4 + 4096;

pub fn routes() -> axum::Router<Shared> {
    routes_from(CatalogueSource { index: CATALOG.into(), releases: RELEASES.into() })
}

fn routes_from(source: CatalogueSource) -> axum::Router<Shared> {
    use axum::routing::{any, get, post, put};
    axum::Router::new()
        .route("/api/panel-scripts", get(root).post(root))
        .route("/api/panel-scripts/inspect", post(inspect))
        .route("/api/panel-scripts/catalog", get(catalog::catalog))
        .route("/api/panel-scripts/catalog/install", post(catalog::catalog_install))
        .route("/api/panel-scripts/integrations", get(super::scripts_integration::integrations_catalog))
        .route("/api/panel-scripts/integrations/install", post(super::scripts_integration::integration_install))
        .route("/api/panel-scripts/dev-folder", post(super::script_dev_folder::dev_folder))
        .route("/api/panel-scripts/{id}", any(change))
        .route("/api/panel-scripts/{id}/sources", get(sources))
        .route("/api/panel-scripts/{id}/call", post(call::call))
        .route("/api/panel-scripts/{id}/data", put(super::script_plugin_data::put_data))
        .route("/api/panel-scripts/{id}/worktree", post(capabilities::confirm_worktree))
        .route("/api/panel-scripts/{id}/viewport-frame", post(super::scripts_integration::viewport_frame))
        .layer(Extension(source))
}

fn listed(rows: &[Record]) -> Value {
    json!(
        rows.iter()
            .map(|row| {
                let mut item = json!({"manifest":&row.manifest,"digest":&row.digest,"enabled":row.enabled});
                if let Some(plugin_id) = &row.plugin_id {
                    item["pluginId"] = json!(plugin_id);
                }
                item
            })
            .collect::<Vec<_>>()
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Install {
    archive_base64: String,
    digest: String,
    installed: Option<String>,
    acknowledged: bool,
}

// Keep install bodies compatible with servers that reject unknown JSON fields.
pub(super) fn enable_by_default(req: &Request) -> bool {
    req.uri().query().is_some_and(|query| query.split('&').any(|pair| pair == "enableByDefault=true"))
}

async fn root(State(app): State<Shared>, Extension(principal): Extension<Principal>, req: Request) -> Response {
    let result = async {
        if req.method() == Method::GET {
            return Ok(listed(&read_cached(&app)?));
        }
        let enable = enable_by_default(&req);
        let p: Install = payload(req, REQUEST_LIMIT).await?;
        if !p.acknowledged || !digest(&p.digest) || p.installed.as_deref().is_some_and(|value| !digest(value)) {
            return Err(INVALID);
        }
        let mut record = parse(&app, decode(p.archive_base64)?).await?;
        if principal.0.is_cancelled() {
            return Err(DISABLED);
        }
        if record.digest != p.digest {
            return Err(CONFLICT);
        }
        record.enabled = enable;
        store_async(&app, record, Some(p.installed)).await
    }
    .await;
    response(result)
}

async fn inspect(State(app): State<Shared>, req: Request) -> Response {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Inspect {
        archive_base64: String,
    }
    response(
        async {
            let p: Inspect = payload(req, REQUEST_LIMIT).await?;
            let record = parse(&app, decode(p.archive_base64)?).await?;
            Ok(json!({"manifest":record.manifest,"digest":record.digest}))
        }
        .await,
    )
}

async fn change(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Change {
        digest: String,
        enabled: Option<bool>,
    }
    let removal = *req.method() == Method::DELETE;
    if !removal && *req.method() != Method::PATCH {
        return unavailable();
    }
    response(
        async {
            let p: Change = payload(req, 8192).await?;
            if principal.0.is_cancelled() {
                return Err(DISABLED);
            }
            if !digest(&p.digest) || p.enabled.is_some() == removal {
                return Err(INVALID);
            }
            with_store_lock(&app, move |app| {
                let mut data = read(app)?;
                let position = data.iter().position(|row| row.manifest.id == id).ok_or(MISSING)?;
                if data[position].digest != p.digest {
                    return Err(CONFLICT);
                }
                let removed_plugin = match p.enabled {
                    Some(enabled) => {
                        data[position].enabled = enabled;
                        None
                    }
                    None => Some(data.remove(position).effective_plugin_id().to_owned()),
                };
                save(app, &data)?;
                if removal {
                    // Its notes and pushed snapshots go with it, best effort once the store no longer lists it.
                    let _ = std::fs::remove_dir_all(super::script_notes::folder(app, &id));
                    if let Some(plugin_key) = removed_plugin.as_deref()
                        && !data.iter().any(|row| row.effective_plugin_id() == plugin_key)
                    {
                        app.panel_plugin_data.clear(&[plugin_key]);
                    }
                }
                Ok(json!({"changed":true}))
            })
            .await
        }
        .await,
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Exact {
    digest: String,
}

async fn sources(
    State(app): State<Shared>,
    Path(id): Path<String>,
    query: Result<Query<Exact>, axum::extract::rejection::QueryRejection>,
) -> Response {
    response((|| {
        let Query(p) = query.map_err(|_| INVALID)?;
        // The script's own modules: OpenCode files are OpenCode's, never the panel's.
        let files: BTreeMap<String, String> = with_granted(&app, &id, &p.digest, |record| {
            Ok(record
                .files
                .iter()
                .filter(|(name, _)| is_module_name(name))
                .map(|(name, text)| (name.clone(), text.clone()))
                .collect())
        })?;
        Ok(json!({"files": files}))
    })())
}

#[cfg(test)]
mod route_tests;
#[cfg(test)]
mod tests;
