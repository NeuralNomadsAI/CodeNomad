//! Binary live viewport frame transport (`POST /api/panel-scripts/{id}/viewport-frame`).
//!
//! Avoids JSON base64 overhead on desktop loopback by fetching raw RGBA directly from the host's
//! authenticated loopback endpoint when advertised by the trusted OpenCode integration plugin.

use std::{sync::LazyLock, time::Duration};

use axum::{
    Extension,
    body::Body,
    extract::{Path, Request, State},
    http::{HeaderValue, StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::super::{
    Failure, INVALID, LIMIT, MISSING, UNAVAILABLE, payload, response,
    scripts::{CALL_TIMEOUT, granted_check, granted_permission, valid_integration_id},
};
use super::{read_bounded, read_json_bounded};
use crate::{Shared, auth::Principal};

const MAX_RGBA_BYTES: usize = 16 * 1024 * 1024;
const MAX_ENCODED_FRAME_BYTES: usize = 12 * 1024 * 1024;
const MAX_FRAME_DIM: u32 = 4096;

static LOCAL_FRAME_FETCH: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("static loopback frame client")
});

pub(super) fn valid_local_rgba_path(path: &str) -> bool {
    path.starts_with("/api/")
        && path.len() <= 128
        && !path.contains("..")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'_' | b'-' | b'.' | b'?' | b'=' | b'&'))
}

fn valid_frame_token(token: &str) -> bool {
    !token.is_empty() && token.len() <= 128 && token.bytes().all(|b| b.is_ascii_graphic())
}

fn header_value_u64(value: u64) -> HeaderValue {
    HeaderValue::from_str(&value.to_string()).expect("decimal header")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ViewportFrameRequest {
    instance_id: String,
    digest: String,
    #[serde(rename = "sessionID")]
    session_id: Option<String>,
    #[serde(default)]
    input: Value,
    #[serde(default)]
    prefer_rgba: bool,
}

/// Binary viewport frame endpoint (`POST /api/panel-scripts/{id}/viewport-frame`).
/// Avoids JSON base64 overhead on desktop loopback by fetching raw RGBA directly from the host's
/// authenticated loopback endpoint when advertised by the trusted OpenCode integration plugin.
pub(in crate::extensions) async fn viewport_frame(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Path(id): Path<String>,
    req: Request,
) -> Response {
    let remote = crate::auth::tls::https_only(&req).is_some();
    let work = async {
        let p: ViewportFrameRequest = payload(req, 16 * 1024).await?;
        let prefer_rgba = p.prefer_rgba && !remote;
        granted_permission(&app, &id, &p.digest, "integration.viewport")?;
        let Some(sid) = p.session_id.as_deref() else {
            return Ok(Status::NO_CONTENT.into_response());
        };
        let integration = p.input["integration"].as_str().filter(|id| valid_integration_id(id)).ok_or(INVALID)?;
        let workspace = app.workspace(&p.instance_id).map_err(|_| MISSING)?;
        let deadline = Instant::now() + CALL_TIMEOUT;
        let endpoint = app.native.acquire(deadline).await.map_err(|_| UNAVAILABLE)?;
        let route = format!("neuralnomads.{integration}/viewportFrame");
        let mut rpc_input = if p.input.is_object() { p.input.clone() } else { json!({}) };
        if let Some(obj) = rpc_input.as_object_mut() {
            obj.insert("sessionID".into(), json!(sid));
            if prefer_rgba && !obj.contains_key("format") {
                obj.insert("format".into(), json!("rgba_local"));
            }
        }
        let dir = crate::sessions::pruning::panel_session_directory(&app, &workspace, &endpoint, sid, deadline)
            .await
            .map_err(|()| UNAVAILABLE)?;
        granted_check(&app, &id, &p.digest)?;
        let resp = tokio::time::timeout_at(deadline, app.native.rpc(&endpoint, &route, &dir, &rpc_input).send())
            .await
            .map_err(|_| UNAVAILABLE)?
            .map_err(|_| UNAVAILABLE)?;
        if !resp.status().is_success() {
            return Ok(Status::NO_CONTENT.into_response());
        }
        let body = read_json_bounded(resp, 16 * 1024 * 1024).await?;
        let out = body.get("output").unwrap_or(&body);
        if out["status"] == "unavailable" {
            return Ok(Status::NO_CONTENT.into_response());
        }
        let width = out["width"].as_u64().unwrap_or(0) as u32;
        let height = out["height"].as_u64().unwrap_or(0) as u32;
        let frame_seq = out["frame_seq"].as_u64().unwrap_or(0);

        // Path 1: zero-base64 loopback raw RGBA8 fetch from trusted local host.
        if prefer_rgba
            && let Some(local) = out.get("local_rgba").and_then(Value::as_object)
            && let Some(port) = local.get("port").and_then(Value::as_u64).and_then(|v| u16::try_from(v).ok())
            && port >= 1024
            && let Some(path) = local.get("path").and_then(Value::as_str).filter(|s| valid_local_rgba_path(s))
            && let Some(token) = local.get("token").and_then(Value::as_str).filter(|s| valid_frame_token(s))
        {
            let url = format!("http://127.0.0.1:{port}{path}");
            let raw_resp =
                LOCAL_FRAME_FETCH.get(&url).header("x-usd-frame-token", token).send().await.map_err(|_| UNAVAILABLE)?;
            if raw_resp.status().is_success() {
                let hdr_w = raw_resp
                    .headers()
                    .get("x-width")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(width);
                let hdr_h = raw_resp
                    .headers()
                    .get("x-height")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(height);
                let hdr_seq = raw_resp
                    .headers()
                    .get("x-frame-seq")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(frame_seq);
                let bytes = read_bounded(raw_resp, MAX_RGBA_BYTES).await?;
                let expected = (hdr_w as usize).checked_mul(hdr_h as usize).and_then(|n| n.checked_mul(4));
                if hdr_w > 0
                    && hdr_h > 0
                    && hdr_w <= MAX_FRAME_DIM
                    && hdr_h <= MAX_FRAME_DIM
                    && expected == Some(bytes.len())
                {
                    granted_check(&app, &id, &p.digest)?;
                    let mut out_resp = Response::new(Body::from(bytes));
                    let h = out_resp.headers_mut();
                    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
                    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
                    h.insert("x-frame-format", HeaderValue::from_static("rgba8"));
                    h.insert("x-frame-width", header_value_u64(u64::from(hdr_w)));
                    h.insert("x-frame-height", header_value_u64(u64::from(hdr_h)));
                    h.insert("x-frame-seq", header_value_u64(hdr_seq));
                    return Ok(out_resp);
                }
            }
        }

        // Path 2: decode base64 once on server-rs and send binary PNG/JPEG to the Rune client.
        if let Some(b64) = out["data_base64"].as_str() {
            if b64.len() > MAX_ENCODED_FRAME_BYTES.div_ceil(3) * 4 {
                return Err(LIMIT);
            }
            let bytes = STANDARD.decode(b64).map_err(|_| UNAVAILABLE)?;
            let mime = match out["mime"].as_str() {
                Some("image/png") => "image/png",
                Some("image/jpeg") => "image/jpeg",
                Some("image/webp") => "image/webp",
                _ => "application/octet-stream",
            };
            granted_check(&app, &id, &p.digest)?;
            let mut out_resp = Response::new(Body::from(bytes));
            let h = out_resp.headers_mut();
            h.insert(header::CONTENT_TYPE, HeaderValue::from_static(mime));
            h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            h.insert("x-frame-format", HeaderValue::from_static("encoded"));
            h.insert("x-frame-width", header_value_u64(u64::from(width)));
            h.insert("x-frame-height", header_value_u64(u64::from(height)));
            h.insert("x-frame-seq", header_value_u64(frame_seq));
            return Ok(out_resp);
        }

        Ok::<Response, Failure>(Status::NO_CONTENT.into_response())
    };
    tokio::select! {
        biased;
        _ = principal.0.cancelled() => crate::auth::unauthorized().into_response(),
        result = work => match result {
            Ok(resp) => resp,
            Err(err) => response(Err(err)),
        },
    }
}
