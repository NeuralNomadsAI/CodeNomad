//! Integration-bundled panel catalog listing and explicit-consent installation endpoints.

use std::time::Duration;

use axum::{
    Extension,
    extract::{Query, Request, State},
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use serde_json::json;
use tokio::time::Instant;

use super::super::{
    CONFLICT, DISABLED, Failure, INVALID, MISSING, Manifest, UNAVAILABLE, digest, payload, response,
    scripts::{self, CALL_TIMEOUT, Record, store_async, valid_integration_id},
};
use super::{bundle_allowed_for_plugin, discovery::discover_integration_panels, parse_panel_bundle, read_json_bounded};
use crate::{Shared, auth::Principal};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::extensions) struct IntegrationsQuery {
    instance_id: String,
}

/// Lists Rune panel packages bundled by active OpenCode integrations for the workspace.
/// Code is never executed or newly installed from here: entries appear for review alongside the catalogue
/// (an installed panel follows its integration's updates, see `follow_integration_panels`).
pub(in crate::extensions) async fn integrations_catalog(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    query: Result<Query<IntegrationsQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let work = async {
        let Query(q) = query.map_err(|_| INVALID)?;
        let _ = app.workspace(&q.instance_id).map_err(|_| MISSING)?;
        Ok(json!(discover_integration_panels(&app, &principal, Some(&q.instance_id)).await))
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
        result = work => response(result),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IntegrationInstall {
    instance_id: String,
    integration_id: String,
    id: String,
    digest: String,
    manifest: Manifest,
    #[serde(default)]
    installed: Option<String>,
    acknowledged: bool,
}

pub(super) async fn fetch_panel_bundle(
    app: &Shared,
    endpoint: &crate::opencode::Endpoint,
    integration_id: &str,
    expected_manifest_id: &str,
    dir: &str,
    deadline: Instant,
) -> Result<(Record, String), Failure> {
    // Legacy clients pass the short integration id ("usd") for `neuralnomads.usd`; current clients
    // pass the exact OpenCode plugin id (`rpc_id`), preventing any collision between `neuralnomads.<id>`
    // and a third-party plugin named `<id>`.
    let rpc_id =
        if valid_integration_id(integration_id) && expected_manifest_id == format!("neuralnomads.{integration_id}") {
            format!("neuralnomads.{integration_id}")
        } else {
            integration_id.to_owned()
        };
    if !bundle_allowed_for_plugin(&rpc_id, expected_manifest_id) {
        return Err(INVALID);
    }
    let route = format!("{rpc_id}/panelBundle");
    let resp = tokio::time::timeout_at(deadline, app.native.rpc(endpoint, &route, dir, &json!({})).send())
        .await
        .map_err(|_| UNAVAILABLE)?
        .map_err(|_| UNAVAILABLE)?;
    if !resp.status().is_success() {
        return Err(UNAVAILABLE);
    }
    let body = tokio::time::timeout_at(deadline, read_json_bounded(resp, 4 * 1024 * 1024))
        .await
        .map_err(|_| UNAVAILABLE)??;
    let out = body.get("output").unwrap_or(&body);
    let (mut record, description) = parse_panel_bundle(out)?;
    if !bundle_allowed_for_plugin(&rpc_id, &record.manifest.id) {
        return Err(INVALID);
    }
    record.plugin_id = Some(rpc_id);
    Ok((record, description))
}

/// Installs an explicitly reviewed panel bundled by an active OpenCode plugin.
pub(in crate::extensions) async fn integration_install(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    req: Request,
) -> Response {
    integration_install_with_timeout(app, principal, req, CALL_TIMEOUT).await
}

pub(in crate::extensions) async fn integration_install_with_timeout(
    app: Shared,
    principal: Principal,
    req: Request,
    timeout: Duration,
) -> Response {
    let work = async {
        let enable = scripts::enable_by_default(&req);
        let p: IntegrationInstall = payload(req, 16 * 1024).await?;
        if !p.acknowledged
            || !super::super::script_plugin_data::valid_plugin_id(&p.integration_id)
            || !digest(&p.digest)
            || p.installed.as_deref().is_some_and(|value| !digest(value))
        {
            return Err(INVALID);
        }
        let workspace = app.workspace(&p.instance_id).map_err(|_| MISSING)?;
        let deadline = Instant::now() + timeout;
        let endpoint = app.native.acquire(deadline).await.map_err(|_| UNAVAILABLE)?;
        let dir = workspace.path.to_string_lossy();
        let (mut record, _description) =
            fetch_panel_bundle(&app, &endpoint, &p.integration_id, &p.id, &dir, deadline).await?;
        if principal.0.is_cancelled() {
            return Err(DISABLED);
        }
        if record.manifest.id != p.id || record.digest != p.digest || record.manifest != p.manifest {
            return Err(CONFLICT);
        }
        record.enabled = enable;
        store_async(&app, record, Some(p.installed)).await
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
        result = work => response(result),
    }
}
