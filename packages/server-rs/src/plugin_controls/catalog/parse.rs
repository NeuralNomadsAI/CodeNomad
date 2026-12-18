//! Catalog schema validation (`opencode/integrations/contract.ts`) and BOM-tolerant UTF-8 JSON parsing.

use std::collections::{BTreeMap, HashSet};

use serde_json::Value;

use super::{
    INTEGRATION_CATALOG_MAX_BYTES, IntegrationCatalog, IntegrationCatalogApp, IntegrationCatalogEntry,
    IntegrationCatalogSources,
};

const INTEGRATION_CATALOG_MAX_ENTRIES: usize = 64;

pub(super) fn valid_revision(value: &str) -> bool {
    let Some((tag, rest)) = value.split_once('#') else { return false };
    if valid_catalog_tag(tag).is_none() {
        return false;
    }
    let Some((id, updated)) = rest.split_once('@') else { return false };
    (1..=20).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_digit())
        && (1..=64).contains(&updated.len())
        && !updated.chars().any(char::is_whitespace)
}

pub(super) fn valid_catalog_tag(tag: &str) -> Option<u64> {
    let num = tag.strip_prefix("catalog-v")?;
    if num == "0" {
        return Some(0);
    }
    if !(1..=9).contains(&num.len()) || !num.bytes().all(|b| b.is_ascii_digit()) || num.starts_with('0') {
        return None;
    }
    num.parse::<u64>().ok()
}

pub(crate) fn valid_integration_id(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..].iter().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

fn valid_neuralnomads_id(s: &str) -> bool {
    s.strip_prefix("neuralnomads.").is_some_and(valid_integration_id)
}

fn valid_package_name(s: &str) -> bool {
    s.strip_prefix("@neuralnomads/opencode-").is_some_and(valid_integration_id)
}

pub(crate) fn valid_range(s: &str) -> bool {
    let len = s.chars().count();
    (1..=64).contains(&len)
        && s.bytes().all(|b| {
            b.is_ascii_digit()
                || matches!(b, b'x' | b'X' | b'*' | b'^' | b'~' | b'<' | b'>' | b'=' | b'|' | b'.' | b' ' | b'-')
        })
}

fn valid_display_name(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("OpenCode for ") else { return false };
    let mut chars = rest.chars();
    let Some(first) = chars.next() else { return false };
    // ECMAScript `\S` rejects all JS whitespace (including U+FEFF), and `.` excludes line terminators.
    !crate::shared::js_space(first)
        && !rest.chars().any(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
        && s.chars().count() <= 60
}

fn valid_locale_key(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_lowercase() || !bytes[1].is_ascii_lowercase() {
        return false;
    }
    if bytes.len() == 2 {
        return true;
    }
    if bytes[2] != b'-' {
        return false;
    }
    let region = &bytes[3..];
    (2..=4).contains(&region.len()) && region[0].is_ascii_uppercase() && region[1..].iter().all(u8::is_ascii_alphabetic)
}

fn valid_min_app_version(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    (1..=3).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

fn valid_positive_safe_int(value: &Value) -> bool {
    let Some(n) = value.as_f64() else { return false };
    n.is_finite() && n.fract() == 0.0 && (1.0..=9_007_199_254_740_991.0).contains(&n)
}

/// Validates the complete `integrationCatalogSchema` (`opencode/integrations/contract.ts:95-131`).
pub(crate) fn parse_catalog_value(value: &Value) -> Option<IntegrationCatalog> {
    let obj = value.as_object()?;
    if obj.len() != 2 || obj.get("schemaVersion").and_then(Value::as_f64) != Some(1.0) {
        return None;
    }
    let list = obj.get("integrations")?.as_array()?;
    if list.len() > INTEGRATION_CATALOG_MAX_ENTRIES {
        return None;
    }
    let serialized = serde_json::to_vec(value).ok()?;
    if serialized.len() > INTEGRATION_CATALOG_MAX_BYTES {
        return None;
    }

    let mut ids = HashSet::new();
    let mut packages = HashSet::new();
    let mut plugins = HashSet::new();
    let mut rpcs = HashSet::new();
    let mut out = Vec::with_capacity(list.len());

    for item in list {
        let entry = item.as_object()?;
        if entry.keys().any(|k| {
            !matches!(
                k.as_str(),
                "id" | "package"
                    | "range"
                    | "displayName"
                    | "family"
                    | "plugin"
                    | "rpc"
                    | "summary"
                    | "app"
                    | "host"
                    | "vendor"
                    | "docs"
                    | "status"
                    | "sources"
            )
        }) {
            return None;
        }
        let id = entry.get("id")?.as_str()?;
        let package = entry.get("package")?.as_str()?;
        let range = entry.get("range")?.as_str()?;
        let display_name = entry.get("displayName")?.as_str()?;
        let family = entry.get("family")?.as_str()?;
        let plugin = entry.get("plugin")?.as_str()?;
        let rpc = entry.get("rpc")?.as_str()?;
        let docs = entry.get("docs")?.as_str()?;
        let status = entry.get("status")?.as_str()?;

        if !valid_integration_id(id)
            || !valid_package_name(package)
            || !valid_range(range)
            || !valid_display_name(display_name)
            || !matches!(family, "native" | "vendor-mcp" | "api")
            || !valid_neuralnomads_id(plugin)
            || !valid_neuralnomads_id(rpc)
            || !docs.starts_with("https://github.com/NeuralNomadsAI/opencode-integrations/")
            || docs.chars().count() > 300
            || !matches!(status, "preview" | "stable" | "deprecated")
        {
            return None;
        }

        // `summary`: record of locale -> 1..=300 code points, must include `"en"`, max 16 keys.
        let summary = entry.get("summary")?.as_object()?;
        if summary.is_empty() || summary.len() > 16 || !summary.contains_key("en") {
            return None;
        }
        let mut parsed_summary = BTreeMap::new();
        for (locale, text) in summary {
            let text_str = text.as_str()?;
            let cp = text_str.chars().count();
            if !valid_locale_key(locale) || !(1..=300).contains(&cp) {
                return None;
            }
            parsed_summary.insert(locale.clone(), text_str.to_owned());
        }

        // `app`: strict `{ name: 1..=60, versions?: range }`.
        let app = entry.get("app")?.as_object()?;
        if app.keys().any(|k| !matches!(k.as_str(), "name" | "versions")) {
            return None;
        }
        let app_name = app.get("name")?.as_str()?;
        if !(1..=60).contains(&app_name.chars().count()) {
            return None;
        }
        let app_versions = match app.get("versions") {
            None => None,
            Some(versions) => {
                let s = versions.as_str().filter(|v| valid_range(v))?;
                Some(s.to_owned())
            }
        };

        // `host`: required iff `family == "native"`; strict `{ protocol: int >= 1, range: range }`.
        let host = entry.get("host");
        if (family == "native") != host.is_some() {
            return None;
        }
        if let Some(host_val) = host {
            let hobj = host_val.as_object()?;
            if hobj.len() != 2
                || !hobj.get("protocol").is_some_and(valid_positive_safe_int)
                || !hobj.get("range").and_then(Value::as_str).is_some_and(valid_range)
            {
                return None;
            }
        }

        // `vendor`: only allowed for `vendor-mcp`; strict `{ server: 1..=80, minAppVersion?: ... }`.
        let vendor = entry.get("vendor");
        if family != "vendor-mcp" && vendor.is_some() {
            return None;
        }
        if let Some(vendor_val) = vendor {
            let vobj = vendor_val.as_object()?;
            if vobj.keys().any(|k| !matches!(k.as_str(), "server" | "minAppVersion")) {
                return None;
            }
            let server = vobj.get("server")?.as_str()?;
            if !(1..=80).contains(&server.chars().count()) {
                return None;
            }
            if let Some(min_v) = vobj.get("minAppVersion")
                && !min_v.as_str().is_some_and(valid_min_app_version)
            {
                return None;
            }
        }

        // `sources`: optional strict `{ git?: string[] <= 8 }`.
        let sources = match entry.get("sources") {
            None => None,
            Some(v) => {
                let sobj = v.as_object()?;
                if sobj.keys().any(|k| k != "git") {
                    return None;
                }
                let git = match sobj.get("git") {
                    None => Vec::new(),
                    Some(g) => {
                        let arr = g.as_array()?;
                        if arr.len() > 8 {
                            return None;
                        }
                        let mut prefixes = Vec::with_capacity(arr.len());
                        for p in arr {
                            let ps = p.as_str()?;
                            if !ps.starts_with("github:NeuralNomadsAI/opencode-integrations#")
                                || ps.chars().count() > 200
                            {
                                return None;
                            }
                            prefixes.push(ps.to_owned());
                        }
                        prefixes
                    }
                };
                Some(IntegrationCatalogSources { git })
            }
        };

        if !ids.insert(id.to_owned())
            || !packages.insert(package.to_owned())
            || !plugins.insert(plugin.to_owned())
            || !rpcs.insert(rpc.to_owned())
        {
            return None;
        }
        out.push(IntegrationCatalogEntry {
            id: id.to_owned(),
            family: family.to_owned(),
            package: package.to_owned(),
            range: range.to_owned(),
            display_name: display_name.to_owned(),
            plugin: plugin.to_owned(),
            rpc: rpc.to_owned(),
            summary: parsed_summary,
            app: IntegrationCatalogApp { name: app_name.to_owned(), versions: app_versions },
            docs: docs.to_owned(),
            status: status.to_owned(),
            sources,
        });
    }
    Some(IntegrationCatalog { integrations: out })
}

pub(super) fn parse_utf8_json_strip_bom(bytes: &[u8]) -> Option<Value> {
    // Matches JS `new TextDecoder("utf-8", { fatal: true }).decode(bytes)` which strips a leading UTF-8 BOM.
    let body = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    serde_json::from_slice(body).ok()
}
