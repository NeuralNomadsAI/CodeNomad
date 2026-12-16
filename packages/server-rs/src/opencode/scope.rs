//! Session-list cursors: a continuation keeps the native scope it was issued for.
use axum::http::StatusCode as Status;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reqwest::Url;
use serde_json::Value;

use crate::{Error, error};
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorScope {
    Directory { directory: String, global: bool },
    Project(String),
}

impl CursorScope {
    /// Non-root directory continuations and project continuations require live Git
    /// authority so cached worktrees never survive Git loss (`session-list-proxy.ts`).
    pub fn requires_git(&self, exact_root: &str) -> bool {
        match self {
            Self::Directory { directory, .. } => directory != exact_root,
            Self::Project(_) => true,
        }
    }
}

/// Decode and validate one native session-list cursor token.
pub fn decode_cursor_token(cursor: &str) -> Result<CursorScope, Error> {
    let bad = || error(Status::BAD_REQUEST, "Session list does not belong to workspace");
    if cursor.is_empty() || cursor.len() > 65536 {
        return Err(bad());
    }
    let decoded = URL_SAFE_NO_PAD.decode(cursor).map_err(|_| bad())?;
    let value: Value = serde_json::from_slice(&decoded).map_err(|_| bad())?;
    let Some(fields) = value.as_object() else { return Err(bad()) };
    let anchor = &value["anchor"];
    if fields.contains_key("workspaceID")
        || fields.contains_key("workspace")
        || !anchor["id"].as_str().is_some_and(|s| !s.is_empty())
        || !anchor["time"].is_number()
        || !matches!(anchor["direction"].as_str(), Some("next" | "previous"))
        || fields.get("search").is_some_and(|v| !v.is_string())
        || fields.get("order").is_some_and(|v| !matches!(v.as_str(), Some("asc" | "desc")))
        || fields.get("parentID").is_some_and(|v| !v.is_null() && !v.is_string())
    {
        return Err(bad());
    }
    let foreign = || error(Status::FORBIDDEN, "Session list does not belong to workspace");
    if let Some(scope) = value["directory"].as_str().filter(|s| !s.trim().is_empty()) {
        let global = match fields.get("project") {
            None => false,
            Some(Value::String(project)) if project == "global" => true,
            _ => return Err(bad()),
        };
        if fields.contains_key("subpath") {
            return Err(bad());
        }
        Ok(CursorScope::Directory { directory: scope.into(), global })
    } else if let Some(project) = value["project"].as_str().filter(|s| !s.trim().is_empty()) {
        if fields.contains_key("directory") || fields.get("subpath").is_some_and(|p| !p.is_string()) {
            return Err(bad());
        }
        if let Some(path) = value["subpath"].as_str() {
            if !safe_subpath(path) {
                return Err(bad());
            }
            if !matches!(path, "" | ".") {
                return Err(foreign());
            }
        }
        if project == "global" {
            return Err(foreign());
        }
        Ok(CursorScope::Project(project.into()))
    } else {
        Err(bad())
    }
}

// Continuations carry the complete scope; caller-supplied replacement selectors
// cannot widen or replace the scope embedded in the native token.
pub fn parse_cursor(target: &mut Url) -> Result<Option<CursorScope>, Error> {
    let bad = || error(Status::BAD_REQUEST, "Session list does not belong to workspace");
    let pairs: Vec<_> = target.query_pairs().into_owned().collect();
    let mut cursors = pairs.iter().filter(|(key, _)| key == "cursor");
    let Some((_, cursor)) = cursors.next() else { return Ok(None) };
    if cursors.next().is_some() {
        return Err(bad());
    }
    let resolved = decode_cursor_token(cursor)?;
    target.set_query(None);
    target.query_pairs_mut().extend_pairs(
        pairs
            .iter()
            .filter(|(key, _)| !matches!(key.as_str(), "directory" | "location[directory]" | "project" | "subpath")),
    );
    Ok(Some(resolved))
}

pub fn safe_subpath(path: &str) -> bool {
    !path.starts_with(['/', '\\']) && !path.contains(':') && !path.split(['/', '\\']).any(|part| part == "..")
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn target(scoped: Value) -> Url {
        let mut url = Url::parse("http://127.0.0.1:1234/api/session").unwrap();
        url.query_pairs_mut()
            .append_pair("cursor", &URL_SAFE_NO_PAD.encode(scoped.to_string()))
            .append_pair("directory", "/other")
            .append_pair("location[directory]", "/other-bracket")
            .append_pair("project", "foreign")
            .append_pair("subpath", "nested");
        url
    }

    #[test]
    fn directory_cursor_keeps_only_native_scope_and_tracks_global_and_git_requirement() {
        let mut req = target(json!({"directory":"/owned","anchor":{"id":"ses_x","time":15,"direction":"next"}}));
        let parsed = parse_cursor(&mut req).unwrap().unwrap();
        assert_eq!(parsed, CursorScope::Directory { directory: "/owned".into(), global: false });
        assert!(!parsed.requires_git("/owned"));
        assert!(parsed.requires_git("/root"));
        assert_eq!(req.query_pairs().count(), 1);
        assert_eq!(req.query_pairs().next().unwrap().0, "cursor");

        let mut global_dir = target(
            json!({"project":"global","directory":"/owned/wt","anchor":{"id":"ses_x","time":15,"direction":"next"}}),
        );
        let parsed_global = parse_cursor(&mut global_dir).unwrap().unwrap();
        assert_eq!(parsed_global, CursorScope::Directory { directory: "/owned/wt".into(), global: true });
        assert!(parsed_global.requires_git("/owned"));
        assert!(!parsed_global.requires_git("/owned/wt"));
        assert_eq!(global_dir.query_pairs().count(), 1);
        assert_eq!(global_dir.query_pairs().next().unwrap().0, "cursor");

        // Exact untrimmed directory string is preserved so trailing-space aliases never match root.
        let mut padded = target(
            json!({"project":"global","directory":"/owned ","anchor":{"id":"ses_x","time":15,"direction":"next"}}),
        );
        let parsed_padded = parse_cursor(&mut padded).unwrap().unwrap();
        assert_eq!(parsed_padded, CursorScope::Directory { directory: "/owned ".into(), global: true });
        assert!(parsed_padded.requires_git("/owned"));

        let mut proj = target(json!({"project":"proj_1","anchor":{"id":"ses_x","time":15,"direction":"next"}}));
        let parsed_proj = parse_cursor(&mut proj).unwrap().unwrap();
        assert_eq!(parsed_proj, CursorScope::Project("proj_1".into()));
        assert!(parsed_proj.requires_git("/owned"));
    }

    #[test]
    fn foreign_and_invalid_cursors_fail_before_dispatch() {
        let project_global = json!({"project":"global","anchor":{"id":"ses_x","time":15,"direction":"next"}});
        assert_eq!(parse_cursor(&mut target(project_global)).unwrap_err().0, Status::FORBIDDEN);
        let project_global_subpath =
            json!({"project":"global","subpath":"repo","anchor":{"id":"ses_x","time":15,"direction":"next"}});
        assert_eq!(parse_cursor(&mut target(project_global_subpath)).unwrap_err().0, Status::FORBIDDEN);
        let project_global_dot =
            json!({"project":"global","subpath":".","anchor":{"id":"ses_x","time":15,"direction":"next"}});
        assert_eq!(parse_cursor(&mut target(project_global_dot)).unwrap_err().0, Status::FORBIDDEN);
        let project_global_bad_subpath =
            json!({"project":"global","subpath":"../escape","anchor":{"id":"ses_x","time":15,"direction":"next"}});
        assert_eq!(parse_cursor(&mut target(project_global_bad_subpath)).unwrap_err().0, Status::BAD_REQUEST);
        let non_global_with_dir =
            json!({"project":"proj_1","directory":"/owned","anchor":{"id":"ses_x","time":15,"direction":"next"}});
        assert_eq!(parse_cursor(&mut target(non_global_with_dir)).unwrap_err().0, Status::BAD_REQUEST);
        let global_dir_with_subpath = json!({
            "project":"global","directory":"/owned","subpath":"sub",
            "anchor":{"id":"ses_x","time":15,"direction":"next"}
        });
        assert_eq!(parse_cursor(&mut target(global_dir_with_subpath)).unwrap_err().0, Status::BAD_REQUEST);
        let valid = json!({"directory":"/owned","anchor":{"id":"ses_x","time":15,"direction":"next"}});
        let mut conflict = valid.clone();
        conflict["workspaceID"] = json!("workspace");
        assert_eq!(parse_cursor(&mut target(conflict)).unwrap_err().0, Status::BAD_REQUEST);
        let mut malformed = valid;
        malformed["anchor"]["direction"] = json!("foreign");
        assert_eq!(parse_cursor(&mut target(malformed)).unwrap_err().0, Status::BAD_REQUEST);
        let mut prefixed = Url::parse("http://127.0.0.1:1234/api/session").unwrap();
        prefixed.query_pairs_mut().append_pair(
            "cursor",
            &format!(
                "cn_global_{}",
                URL_SAFE_NO_PAD.encode(
                    json!({"project":"proj_1","anchor":{"id":"ses_x","time":15,"direction":"next"}}).to_string()
                )
            ),
        );
        assert_eq!(parse_cursor(&mut prefixed).unwrap_err().0, Status::BAD_REQUEST);
    }
}
