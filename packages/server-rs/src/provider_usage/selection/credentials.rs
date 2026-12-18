use serde_json::{Value, json};

use super::super::{
    google, model_key,
    quota_marks::{FailureKind, Limit},
    shared::{hash, jwt, num, text},
};
use super::AdapterSpec;

const MAX_SECRET_UTF16: usize = 16_384;

/// Server-only projected credential for selection. Never log, cache or serialize it.
pub(in crate::provider_usage) struct SelectionCredential {
    pub identity: String,
    pub login: Option<String>,
    pub(super) kind: CredentialKind,
}

impl SelectionCredential {
    pub(in crate::provider_usage) fn readable(&self) -> bool {
        !matches!(&self.kind, CredentialKind::Usage { integration_id: "github-copilot", projected }
            if projected.get("enterpriseUrl").is_some())
    }

    pub(in crate::provider_usage) fn quota_scope(&self, model_id: Option<&str>) -> String {
        match &self.kind {
            CredentialKind::Google { method_id, .. } => google::quota_scope(Some(method_id.as_str()), model_id),
            CredentialKind::Usage { integration_id: "anthropic", .. } => model_id.map(model_key).unwrap_or_default(),
            _ => String::new(),
        }
    }

    pub(in crate::provider_usage) fn failure_limit(&self, scope: &str, kind: FailureKind) -> Limit {
        match (&self.kind, kind) {
            (CredentialKind::Usage { integration_id: "anthropic", .. }, FailureKind::AccountBudget) => {
                Limit::Budget(String::new())
            }
            (CredentialKind::Usage { integration_id: "anthropic", .. }, FailureKind::ModelBudget) => {
                Limit::Budget(scope.to_owned())
            }
            (CredentialKind::Usage { integration_id: "anthropic", .. }, _) => {
                kind.claude_limit_for(scope).unwrap_or_else(|| Limit::Scope(scope.to_owned()))
            }
            (CredentialKind::Usage { integration_id: "github-copilot", .. }, FailureKind::Chat) => Limit::Chat,
            (CredentialKind::Usage { integration_id: "github-copilot", .. }, FailureKind::Premium) => Limit::Premium,
            _ => Limit::Scope(scope.to_owned()),
        }
    }
}

pub(super) enum CredentialKind {
    Codex { access: String, account_id: String },
    Go { projected: Value },
    Google { method_id: String, projected: Value },
    Usage { integration_id: &'static str, projected: Value },
}

pub(in crate::provider_usage) fn display_email(email: &str) -> bool {
    if email.encode_utf16().count() > 254
        || email.chars().any(|ch| ch.is_whitespace() || ch.is_ascii_control() || ch == '\u{feff}')
    {
        return false;
    }
    email.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty()
            && !domain.contains('@')
            && domain.rsplit_once('.').is_some_and(|(name, suffix)| !name.is_empty() && !suffix.is_empty())
    })
}

fn project_one(entry: &Value) -> Option<Value> {
    let v = &entry["value"];
    let id = entry["integrationID"].as_str()?;
    if !matches!(v["type"].as_str(), Some("key" | "oauth")) {
        return None;
    }
    let metadata = &v["metadata"];
    let mut out = if v["type"] == "key" {
        json!({"type": "api", "key": v["key"]})
    } else {
        let mut out = json!({"type": "oauth"});
        for field in ["methodID", "access", "refresh", "expires"] {
            if let Some(val) = v.get(field) {
                out[field] = val.clone();
            }
        }
        if let Some(account) = metadata["accountID"].as_str() {
            out["accountId"] = json!(account);
        }
        if id == "google" {
            if let Some(cid) = entry.get("id") {
                out["credentialID"] = cid.clone();
            }
            if let Some(meta) = v.get("metadata") {
                out["metadata"] = meta.clone();
            }
        }
        if id == "github-copilot"
            && let Some(url) = metadata.get("enterpriseUrl")
        {
            out["enterpriseUrl"] = url.clone();
        }
        out
    };
    if let Some(org) = metadata["orgID"].as_str() {
        out["orgId"] = json!(org);
    }
    if let Some(server) = metadata.get("server").filter(|s| id == "opencode" || s.is_string()) {
        out["server"] = server.clone();
    }
    Some(out)
}

pub(in crate::provider_usage) fn build_credential(
    spec: &AdapterSpec,
    entry: &Value,
    now: u64,
) -> Option<SelectionCredential> {
    if entry["integrationID"].as_str() != Some(spec.integration_id) {
        return None;
    }
    let id = entry["id"].as_str().filter(|id| !id.is_empty() && id.encode_utf16().count() <= 256)?;
    let value = &entry["value"];
    let kind = value["type"].as_str()?;
    if !spec.methods.contains(&kind) {
        return None;
    }
    if spec.integration_id == "openai" {
        if kind != "oauth" {
            return None;
        }
        let method_id = value["methodID"].as_str()?;
        let access = text(&value["access"])?;
        let expires = value["expires"].as_f64()?;
        let limit = (now + 120_000) as f64;
        let claims = jwt(access);
        if !matches!(method_id, "chatgpt-browser" | "chatgpt-headless")
            || !expires.is_finite()
            || expires <= limit
            || claims.get("exp").is_some_and(|v| {
                v.is_null()
                    || v.is_boolean()
                    || v.as_str().is_some_and(|t| crate::shared::js_trim(t).is_empty())
                    || num(v).is_some_and(|exp| exp * 1000.0 <= limit)
            })
        {
            return None;
        }
        let account_id = text(&value["metadata"]["accountID"])
            .or_else(|| text(&claims["https://api.openai.com/auth"]["chatgpt_account_id"]))?
            .to_owned();
        let identity =
            hash(&json!([spec.integration_id, id, method_id, account_id, value["expires"], value["access"]]));
        let email = text(&value["metadata"]["email"])
            .or_else(|| text(&claims["https://api.openai.com/profile"]["email"]))
            .or_else(|| text(&claims["email"]))
            .filter(|email| display_email(email))
            .map(str::to_owned);
        return Some(SelectionCredential {
            identity,
            login: email,
            kind: CredentialKind::Codex { access: value["access"].as_str()?.to_owned(), account_id },
        });
    }

    if spec.integration_id == "google" {
        if kind != "oauth" {
            return None;
        }
        let method_id = value["methodID"].as_str()?;
        if !matches!(method_id, "gemini-cli" | "antigravity") {
            return None;
        }
        let access = text(&value["access"]);
        let packed = text(&value["refresh"]).unwrap_or_default();
        if access.is_some_and(|s| s.encode_utf16().count() > MAX_SECRET_UTF16)
            || packed.encode_utf16().count() > MAX_SECRET_UTF16
        {
            return None;
        }
        let mut parts = packed.split('|');
        let refresh = parts.next().map(str::trim).filter(|s| !s.is_empty());
        let project = parts.next().map(str::trim).filter(|s| !s.is_empty());
        let managed = parts.next().map(str::trim).filter(|s| !s.is_empty());
        if method_id == "antigravity" && managed.or(project).is_none() {
            return None;
        }
        let has_live_access = access.is_some()
            && value["expires"].as_f64().is_some_and(|expires| expires.is_finite() && expires > now as f64);
        if !has_live_access && refresh.is_none() {
            return None;
        }
        let projected = project_one(entry)?;
        let identity = hash(&json!([spec.integration_id, id, projected]));
        let email = text(&value["metadata"]["email"]).filter(|e| display_email(e)).map(str::to_owned);
        return Some(SelectionCredential {
            identity,
            login: email,
            kind: CredentialKind::Google { method_id: method_id.to_owned(), projected },
        });
    }

    if kind == "key" {
        let key_str = value["key"].as_str()?;
        if key_str.encode_utf16().count() > MAX_SECRET_UTF16 || text(&value["key"]).is_none() {
            return None;
        }
    } else {
        let access_str = value["access"].as_str()?;
        if access_str.encode_utf16().count() > MAX_SECRET_UTF16 || text(&value["access"]).is_none() {
            return None;
        }
        if spec.integration_id == "opencode" && value["methodID"] != "device" {
            return None;
        }
    }

    let projected = project_one(entry)?;
    let identity = hash(&json!([spec.integration_id, id, projected]));
    let email = if kind == "oauth" {
        text(&value["metadata"]["email"]).filter(|e| display_email(e)).map(str::to_owned)
    } else {
        None
    };

    let cred_kind = if matches!(spec.integration_id, "opencode-go" | "opencode") {
        CredentialKind::Go { projected }
    } else {
        CredentialKind::Usage { integration_id: spec.integration_id, projected }
    };

    Some(SelectionCredential { identity, login: email, kind: cred_kind })
}
