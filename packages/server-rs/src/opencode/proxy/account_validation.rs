//! Account and workspace-location mutation body validation and live location pinning.
use std::path::PathBuf;

use axum::http::{Method, StatusCode as Status};
use serde_json::Value;

use super::guards::{foreign, is_mcp_toggle};
use crate::{Error, Shared, Workspace, error};

pub(super) struct VerifiedAccountLocation {
    raw: String,
    pub(super) owned: crate::worktrees::ownership::Owned,
    checkout_handle: same_file::Handle,
    anchor: PathBuf,
    anchor_handle: same_file::Handle,
}

pub(super) async fn capture_account_location(
    app: &Shared,
    workspace: &Workspace,
    raw: String,
) -> Result<VerifiedAccountLocation, Error> {
    let owned = Box::pin(crate::worktrees::ownership::resolve(app, workspace, &raw)).await.ok_or_else(foreign)?;
    let dir_path = PathBuf::from(&owned.directory);
    let checkout_path = owned.checkout.clone();
    let (checkout_handle, anchor, anchor_handle) = tokio::task::spawn_blocking(move || {
        let checkout_handle = same_file::Handle::from_path(&checkout_path).ok()?;
        let anchor = crate::worktrees::ownership::existing_directory(&dir_path)?.to_path_buf();
        let anchor_handle = same_file::Handle::from_path(&anchor).ok()?;
        Some((checkout_handle, anchor, anchor_handle))
    })
    .await
    .ok()
    .flatten()
    .ok_or_else(foreign)?;
    Ok(VerifiedAccountLocation { raw, owned, checkout_handle, anchor, anchor_handle })
}

pub(super) async fn verify_account_location_live(
    app: &Shared,
    workspace: &Workspace,
    loc: &VerifiedAccountLocation,
) -> bool {
    if !crate::sessions::permission_mode::workspace_current(app, workspace) {
        return false;
    }
    let Some(latest) = Box::pin(crate::worktrees::ownership::resolve(app, workspace, &loc.raw)).await else {
        return false;
    };
    if latest.directory != loc.owned.directory || latest.checkout != loc.owned.checkout {
        return false;
    }
    let dir_path = PathBuf::from(&latest.directory);
    let checkout_path = latest.checkout;
    let expected_anchor = loc.anchor.clone();
    let handles = tokio::task::spawn_blocking(move || {
        let checkout = same_file::Handle::from_path(&checkout_path).ok()?;
        let anchor_live = crate::worktrees::ownership::existing_directory(&dir_path) == Some(expected_anchor.as_path());
        if !anchor_live {
            return None;
        }
        let anchor = same_file::Handle::from_path(&expected_anchor).ok()?;
        Some((checkout, anchor))
    })
    .await
    .ok()
    .flatten();
    handles.is_some_and(|(checkout, anchor)| checkout == loc.checkout_handle && anchor == loc.anchor_handle)
}

pub(super) struct AccountLocations {
    pub(super) queries: Vec<VerifiedAccountLocation>,
    pub(super) context: Option<VerifiedAccountLocation>,
    pub(super) body: Option<VerifiedAccountLocation>,
}

pub(super) async fn resolve_account_locations(
    app: &Shared,
    workspace: &Workspace,
    data: &serde_json::Map<String, Value>,
    opened: &str,
    requested_dirs: &[String],
    location_context_dir: Option<&str>,
) -> Result<AccountLocations, Error> {
    let invalid_loc = || error(Status::BAD_REQUEST, "Location does not belong to workspace");
    if data.contains_key("workspace") || data.contains_key("workspaceID") {
        return Err(invalid_loc());
    }
    let body_raw: Option<String> = if let Some(loc_val) = data.get("location")
        && !loc_val.is_null()
    {
        let loc = loc_val.as_object().ok_or_else(invalid_loc)?;
        if loc.contains_key("workspace") || loc.contains_key("workspaceID") || loc.keys().any(|k| k != "directory") {
            return Err(invalid_loc());
        }
        let dir = match loc.get("directory") {
            Some(v) => v
                .as_str()
                .filter(|s| !s.trim().is_empty() && !s.contains('\0') && s.encode_utf16().count() <= 4096)
                .ok_or_else(invalid_loc)?,
            None => opened,
        };
        Some(dir.to_owned())
    } else {
        None
    };

    let top_dir_raw: Option<String> = if let Some(dir_val) = data.get("directory") {
        let dir = if dir_val.is_null() {
            opened
        } else {
            dir_val
                .as_str()
                .filter(|s| !s.trim().is_empty() && !s.contains('\0') && s.encode_utf16().count() <= 4096)
                .ok_or_else(invalid_loc)?
        };
        Some(dir.to_owned())
    } else {
        None
    };

    let mut queries = Vec::with_capacity(requested_dirs.len());
    for raw in requested_dirs {
        queries.push(capture_account_location(app, workspace, raw.clone()).await?);
    }
    let context = match location_context_dir {
        Some(raw) => Some(capture_account_location(app, workspace, raw.to_owned()).await?),
        None => None,
    };
    let body = match body_raw {
        Some(raw) => Some(capture_account_location(app, workspace, raw).await?),
        None => None,
    };
    let top_dir = match top_dir_raw {
        Some(raw) => Some(capture_account_location(app, workspace, raw).await?),
        None => None,
    };

    let mut canonical: Option<&str> = None;
    for item in queries.iter().chain(context.iter()).chain(body.iter()).chain(top_dir.iter()) {
        if let Some(prev) = canonical
            && prev != item.owned.directory
        {
            return Err(error(Status::BAD_REQUEST, "Conflicting location context"));
        }
        canonical = Some(item.owned.directory.as_str());
    }
    Ok(AccountLocations { queries, context, body })
}

pub(super) fn validate_account_body(
    route: &str,
    method: &Method,
    data: &serde_json::Map<String, Value>,
    body_empty: bool,
) -> Result<(), Error> {
    let invalid = || error(Status::BAD_REQUEST, "Invalid request body");
    let check_optional_label = |data: &serde_json::Map<String, Value>| -> Result<(), Error> {
        if let Some(v) = data.get("label")
            && !v.is_null()
            && !v.as_str().is_some_and(|s| s.encode_utf16().count() <= 512 && !s.contains('\0'))
        {
            return Err(invalid());
        }
        Ok(())
    };
    let check_optional_answer = |data: &serde_json::Map<String, Value>| -> Result<(), Error> {
        if let Some(v) = data.get("answer")
            && !v.is_null()
            && !v.is_object()
        {
            return Err(invalid());
        }
        Ok(())
    };
    if let Some(rest) = route.strip_prefix("/api/credential/") {
        return match *method {
            Method::PATCH => {
                if body_empty || data.keys().any(|k| !matches!(k.as_str(), "label" | "location")) {
                    return Err(invalid());
                }
                if !data
                    .get("label")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 256 && !s.contains('\0'))
                {
                    return Err(invalid());
                }
                Ok(())
            }
            Method::POST if rest.ends_with("/activate") => {
                if !body_empty && data.keys().any(|k| k != "location") {
                    return Err(invalid());
                }
                Ok(())
            }
            Method::DELETE => {
                if !body_empty && data.keys().any(|k| k != "location") {
                    return Err(invalid());
                }
                Ok(())
            }
            _ => Err(invalid()),
        };
    }
    let Some((_, tail)) = route.strip_prefix("/api/integration/").and_then(|r| r.split_once("/connect/")) else {
        return Err(invalid());
    };
    match (method, tail) {
        (m, "key") if *m == Method::POST => {
            if body_empty || data.keys().any(|k| !matches!(k.as_str(), "key" | "answer" | "label" | "location")) {
                return Err(invalid());
            }
            if !data
                .get("key")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty() && s.len() <= 65_536 && !s.contains('\0'))
            {
                return Err(invalid());
            }
            check_optional_answer(data)?;
            check_optional_label(data)?;
            Ok(())
        }
        (m, "oauth" | "external") if *m == Method::POST => {
            if body_empty || data.keys().any(|k| !matches!(k.as_str(), "methodID" | "answer" | "label" | "location")) {
                return Err(invalid());
            }
            if !data
                .get("methodID")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 256 && !s.contains('\0'))
            {
                return Err(invalid());
            }
            check_optional_answer(data)?;
            check_optional_label(data)?;
            Ok(())
        }
        (m, "command") if *m == Method::POST => {
            if body_empty || data.keys().any(|k| !matches!(k.as_str(), "methodID" | "label" | "location")) {
                return Err(invalid());
            }
            if !data
                .get("methodID")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty() && s.encode_utf16().count() <= 256 && !s.contains('\0'))
            {
                return Err(invalid());
            }
            check_optional_label(data)?;
            Ok(())
        }
        (m, t) if *m == Method::POST && t.starts_with("oauth/") && t.ends_with("/complete") => {
            if body_empty || data.keys().any(|k| !matches!(k.as_str(), "code" | "location")) {
                return Err(invalid());
            }
            if !data
                .get("code")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.trim().is_empty() && s.len() <= 16_384 && !s.contains('\0'))
            {
                return Err(invalid());
            }
            Ok(())
        }
        (m, t) if *m == Method::DELETE && (t.starts_with("oauth/") || t.starts_with("command/")) => {
            if !body_empty && data.keys().any(|k| k != "location") {
                return Err(invalid());
            }
            Ok(())
        }
        _ => Err(invalid()),
    }
}

pub(super) fn validate_workspace_location_body(
    route: &str,
    method: &Method,
    data: &serde_json::Map<String, Value>,
    body_empty: bool,
) -> Result<(), Error> {
    let invalid = || error(Status::BAD_REQUEST, "Invalid request body");
    let valid_spec = |v: &Value| {
        v.as_str().is_some_and(|s| {
            !s.trim().is_empty()
                && s.encode_utf16().count() <= 512
                && !s.contains('\0')
                && !s.chars().any(|c| c.is_ascii_control())
        })
    };
    if is_mcp_toggle(route, method) {
        if !body_empty && data.keys().any(|k| k != "location") {
            return Err(invalid());
        }
        return Ok(());
    }
    if *method == Method::POST && route == "/api/plugin/check" {
        if !body_empty && data.keys().any(|k| !matches!(k.as_str(), "target" | "location")) {
            return Err(invalid());
        }
        if let Some(v) = data.get("target")
            && !v.is_null()
            && !valid_spec(v)
        {
            return Err(invalid());
        }
        return Ok(());
    }
    if *method == Method::POST && route == "/api/plugin/update" {
        if !body_empty && data.keys().any(|k| !matches!(k.as_str(), "targets" | "location")) {
            return Err(invalid());
        }
        if let Some(v) = data.get("targets")
            && !v.is_null()
            && !v.as_array().is_some_and(|items| items.len() <= 128 && items.iter().all(valid_spec))
        {
            return Err(invalid());
        }
        return Ok(());
    }
    Err(invalid())
}
