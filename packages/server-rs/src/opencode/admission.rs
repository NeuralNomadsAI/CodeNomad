//! Admission of a discovered daemon (`runtime-support.ts`, `compatibility/negotiate.ts`): a minimum
//! release, then its declared HTTP contract.
use std::{fmt, time::Duration};

use reqwest::Client;
use serde_json::Value;

use super::daemon::Endpoint;

pub const MINIMUM_VERSION: &str = "2.6.7";

/// Why no connection: an unsupported daemon or no OpenCode at all (HTTP 426 on workspace creation),
/// or any other failure.
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    Unsupported {
        actual: String,
        reason: &'static str,
    },
    /// The OpenCode to run is not on this host.
    Missing(String),
    Failed(String),
}
impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Refusal::Failed(message) | Refusal::Missing(message) => f.write_str(message),
            Refusal::Unsupported { actual, reason } => {
                let why = match *reason {
                    "native_contract" => format!("requires OpenCode {MINIMUM_VERSION} or later"),
                    "session_environment" => "requires PUT /api/session/{sessionID}/environment with variables".into(),
                    _ => "does not expose the canonical session, permission, Form and inbox API contract".into(),
                };
                write!(f, "opencode_update_required: OpenCode {actual}; {why}")
            }
        }
    }
}
/// What `Lifecycle` reports: every connection asks for the status first.
impl From<String> for Refusal {
    fn from(message: String) -> Self {
        if message.starts_with("Host OpenCode service status failed: code ENOENT: ") {
            Refusal::Missing(message)
        } else {
            Refusal::Failed(message)
        }
    }
}

fn parse_release_triplet(version: &str) -> Option<[f64; 3]> {
    let (core, build) = match version.split_once('+') {
        Some((core, build)) => (core, Some(build)),
        None => (version, None),
    };
    if let Some(build) = build
        && (build.is_empty() || !build.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-')))
    {
        return None;
    }
    let mut parts = core.split('.');
    let major = parts.next()?;
    let minor = parts.next()?;
    let patch = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let parse_part = |s: &str| -> Option<f64> {
        (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse::<f64>().unwrap_or(f64::INFINITY))
    };
    Some([parse_part(major)?, parse_part(minor)?, parse_part(patch)?])
}

fn below_release(version: &str, floor: &str) -> bool {
    if let Some(beta) = version.strip_prefix("0.0.0-beta-") {
        return !beta.is_empty() && beta.bytes().all(|b| b.is_ascii_digit());
    }
    let Some(release) = parse_release_triplet(version) else { return false };
    let Some(minimum) = parse_release_triplet(floor) else { return false };
    release < minimum
}

/// `isBelowOpenCodeMinimum`: historical V2 betas, or a plain release below the minimum; other labels pass.
pub fn below_minimum(version: &str) -> bool {
    below_release(version, MINIMUM_VERSION)
}

/// OpenCode 2.7.0 resolves `experimental.<flag>` per key (`FlagResolve.resolve`); plain releases
/// below 2.7.0 resolve them from the highest-priority document with any `experimental` object.
pub fn per_key_experimental_flags(version: &str) -> bool {
    !below_release(version, "2.7.0")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub reload: bool,
    pub automation_run: bool,
    pub job_cancel: bool,
    pub automation_update: bool,
    pub session_import: bool,
}

/// `assertSupportedOpenCode`, then the declared HTTP contract (`negotiateRuntime`): read only, never a
/// trial write.
pub async fn inspect(client: &Client, endpoint: &Endpoint) -> Result<Capabilities, Refusal> {
    let unsupported = |reason| Refusal::Unsupported { actual: endpoint.version.clone(), reason };
    if below_minimum(&endpoint.version) {
        return Err(unsupported("native_contract"));
    }
    let target = endpoint.url.join("/openapi.json").map_err(|_| Refusal::Failed("Missing OpenCode contract".into()))?;
    let response = client
        .get(target)
        .basic_auth("opencode", Some(&endpoint.password))
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|_| Refusal::Failed("Cannot negotiate OpenCode contract".into()))?;
    if !response.status().is_success() {
        return Err(Refusal::Failed(format!(
            "Cannot negotiate OpenCode contract (HTTP {})",
            response.status().as_u16()
        )));
    }
    let document = super::read_json(response, 8 * 1024 * 1024)
        .await
        .map_err(|_| Refusal::Failed("OpenCode contract exceeds limit".into()))?;
    contract(&document).map_err(unsupported)
}

/// The declared contract checks of `negotiateRuntime`.
pub fn contract(document: &Value) -> Result<Capabilities, &'static str> {
    fn resolve_schema<'a>(schemas: &'a Value, schema: &'a Value) -> &'a Value {
        match schema["$ref"].as_str().and_then(|r| r.strip_prefix("#/components/schemas/")) {
            Some(name) => &schemas[name],
            None => schema,
        }
    }
    let schemas = &document["components"]["schemas"];
    let paths = &document["paths"];
    let has = |path: &str, method: &str| paths[path][method].is_object();
    let body = |path: &str, field: &str, method: &str| {
        let schema = &paths[path][method]["requestBody"]["content"]["application/json"]["schema"];
        resolve_schema(schemas, schema)["properties"].get(field).is_some()
    };
    let inbox = &resolve_schema(schemas, &schemas["Session.Inbox.User"])["properties"];
    let modern = has("/api/session/{sessionID}", "patch")
        && has("/api/form", "get")
        && has("/api/session/{sessionID}/form/{formID}", "delete")
        && has("/api/experimental/session/{sessionID}/wait", "post")
        && body("/api/session/{sessionID}/fork", "before", "post")
        && body("/api/session/{sessionID}/command", "name", "post")
        && body("/api/session/{sessionID}/permission/{requestID}/reply", "decision", "post")
        && inbox.get("time").is_some()
        && inbox.get("timeCreated").is_none();
    if !modern {
        return Err("canonical_api");
    }
    if !body("/api/session/{sessionID}/environment", "variables", "put") {
        return Err("session_environment");
    }
    let text = &schemas["Session.Message.Assistant.Text"]["properties"];
    let compaction = &schemas["Session.Message.Compaction.Completed"]["properties"];
    if text.get("native").is_none()
        || text.get("state").is_some()
        || compaction.get("metadata").is_none()
        || compaction.get("recent").is_some()
    {
        return Err("native_contract");
    }
    Ok(Capabilities {
        reload: has("/api/location/reload", "post"),
        automation_run: has("/api/experimental/automation/{automationID}/run", "post"),
        job_cancel: has("/api/experimental/job/{id}/cancel", "post"),
        automation_update: has("/api/experimental/automation/{automationID}", "patch"),
        session_import: has("/api/experimental/session/import", "post"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn below_minimum_matches_release_triplet_and_beta_rules() {
        for version in ["0.0.0-beta-12", "2.6.6", "2.6.6+build.1_a-b"] {
            assert!(below_minimum(version), "expected below minimum: {version}");
        }
        for version in [
            "0.0.0-beta-",
            "0.0.0-beta-12+foo",
            "2.6.7",
            "2.6.6+",
            "2.6.6+a+b",
            "2.6.6-rc.1",
            "2.6.6\n",
            "999999999999999999999999999999.0.0",
        ] {
            assert!(!below_minimum(version), "expected admitted: {version}");
        }
    }

    #[test]
    fn per_key_experimental_flags_starts_at_opencode_2_7_0() {
        for version in ["0.0.0-beta-12", "2.6.7", "2.6.8+b1"] {
            assert!(!per_key_experimental_flags(version), "expected whole-block: {version}");
        }
        for version in ["2.7.0", "2.7.1", "2.8.0", "dev", ""] {
            assert!(per_key_experimental_flags(version), "expected per-key: {version}");
        }
    }
}
