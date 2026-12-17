use super::{
    BindingState, CatalogState, CatalogStatus, ConfiguredSourceRef, ConnectionState,
    ConnectionView, HostAction, HostOffer, HostState, HostStatus, IntegrationApp, IntegrationError,
    IntegrationFamily, IntegrationPlugin, IntegrationResult, IntegrationScope, IntegrationStatus,
    IntegrationView, IntegrationsSnapshot, PluginRuntime, RuntimeState,
    events::{
        valid_display, valid_docs_url, valid_integration_id, valid_offer_id, valid_plain_text,
    },
};
use serde_json::Value;
use std::collections::BTreeMap;

const MAX_INTEGRATIONS: usize = 64;
const MAX_OFFERS: usize = 16;
const MAX_SUMMARIES: usize = 16;
const MAX_NOTICES: usize = 8;

pub fn parse_binding(value: &Value) -> BindingState {
    let Some(map) = value.as_object() else {
        return BindingState::Unknown;
    };
    match (map.len(), map.get("state").and_then(Value::as_str)) {
        (1, Some("none")) => BindingState::None,
        (1, Some("unknown")) => BindingState::Unknown,
        (2, Some("attached")) => match map.get("label").and_then(Value::as_str) {
            Some(label) if valid_display(label, 120) => BindingState::Attached(label.to_owned()),
            _ => BindingState::Unknown,
        },
        _ => BindingState::Unknown,
    }
}

pub(super) fn parse_hosts(value: &Value) -> IntegrationResult<Vec<HostOffer>> {
    let items = value
        .get("offers")
        .and_then(Value::as_array)
        .filter(|list| list.len() <= MAX_OFFERS)
        .ok_or(IntegrationError::Failed)?;
    let mut offers = Vec::with_capacity(items.len());
    for item in items {
        let offer_id = item
            .get("offerID")
            .and_then(Value::as_str)
            .filter(|id| valid_offer_id(id))
            .ok_or(IntegrationError::Failed)?;
        let label = item
            .get("label")
            .and_then(Value::as_str)
            .filter(|label| valid_display(label, 120))
            .ok_or(IntegrationError::Failed)?;
        let document = match item.get("document") {
            None | Some(Value::Null) => None,
            Some(Value::String(doc)) if valid_display(doc, 120) => Some(doc.clone()),
            _ => return Err(IntegrationError::Failed),
        };
        let app_version = match item.get("appVersion") {
            None | Some(Value::Null) => None,
            Some(Value::String(ver)) if valid_display(ver, 64) => Some(ver.clone()),
            _ => return Err(IntegrationError::Failed),
        };
        let protocol_ok = match item.get("protocol").and_then(Value::as_str) {
            Some("ok") => true,
            Some("incompatible") => false,
            _ => return Err(IntegrationError::Failed),
        };
        offers.push(HostOffer {
            offer_id: offer_id.to_owned(),
            label: label.to_owned(),
            document,
            app_version,
            protocol_ok,
        });
    }
    Ok(offers)
}

pub(super) fn parse_snapshot(
    value: &Value,
    requested_dir: &str,
) -> IntegrationResult<IntegrationsSnapshot> {
    let received_dir = value["location"]["directory"]
        .as_str()
        .filter(|dir| {
            crate::absolute_server_path(dir) && crate::same_server_path(dir, requested_dir)
        })
        .ok_or(IntegrationError::Failed)?;
    let catalog_state = match value["catalog"]["state"].as_str() {
        Some("fresh") => CatalogState::Fresh,
        Some("stale") => CatalogState::Stale,
        Some("unavailable") => CatalogState::Unavailable,
        _ => return Err(IntegrationError::Failed),
    };
    let fetched_at = value["catalog"]["fetchedAt"]
        .as_str()
        .filter(|s| valid_plain_text(s, 64))
        .map(str::to_owned);
    let items = value["integrations"]
        .as_array()
        .filter(|list| list.len() <= MAX_INTEGRATIONS)
        .ok_or(IntegrationError::Failed)?;
    let mut integrations = Vec::with_capacity(items.len());
    for item in items {
        integrations.push(parse_entry(item)?);
    }
    let ambiguous_sources = parse_source_refs(value.get("ambiguousSources"));
    Ok(IntegrationsSnapshot {
        directory: received_dir.to_owned(),
        catalog_state,
        fetched_at,
        integrations,
        ambiguous_sources,
    })
}

fn parse_source_refs(raw: Option<&Value>) -> Vec<ConfiguredSourceRef> {
    let Some(items) = raw.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for item in items.iter().take(MAX_INTEGRATIONS * 4) {
        let scope = match item["scope"].as_str() {
            Some("global") => IntegrationScope::Global,
            Some("project") => IntegrationScope::Project,
            _ => continue,
        };
        let Some(entry_index) = item["entryIndex"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
        else {
            continue;
        };
        let expected_revision = item["expectedRevision"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128)
            .map(str::to_owned);
        out.push(ConfiguredSourceRef {
            scope,
            entry_index,
            expected_revision,
        });
    }
    out
}

fn parse_entry(item: &Value) -> IntegrationResult<IntegrationView> {
    let id = item["id"]
        .as_str()
        .filter(|id| valid_integration_id(id))
        .ok_or(IntegrationError::Failed)?;
    let display_name = item["displayName"]
        .as_str()
        .filter(|name| valid_plain_text(name, 80))
        .ok_or(IntegrationError::Failed)?;
    let family = match item["family"].as_str() {
        Some("native") => IntegrationFamily::Native,
        Some("vendor-mcp") => IntegrationFamily::VendorMcp,
        Some("api") => IntegrationFamily::Api,
        _ => return Err(IntegrationError::Failed),
    };
    let mut summary = BTreeMap::new();
    if let Some(map) = item["summary"].as_object() {
        for (locale, text) in map.iter().take(MAX_SUMMARIES) {
            if let Some(value) = text.as_str().filter(|t| valid_plain_text(t, 300)) {
                summary.insert(locale.clone(), value.to_owned());
            }
        }
    }
    let app_name = item["app"]["name"]
        .as_str()
        .filter(|name| valid_plain_text(name, 60))
        .ok_or(IntegrationError::Failed)?;
    let app_versions = item["app"]["versions"]
        .as_str()
        .filter(|ver| valid_plain_text(ver, 64))
        .map(str::to_owned);
    let docs = item["docs"]
        .as_str()
        .filter(|url| valid_docs_url(url, id))
        .map(str::to_owned);
    let catalog_status = match item["catalogStatus"].as_str() {
        Some("preview") => CatalogStatus::Preview,
        Some("stable") => CatalogStatus::Stable,
        Some("deprecated") => CatalogStatus::Deprecated,
        _ => return Err(IntegrationError::Failed),
    };
    let configured = item["configured"]
        .as_bool()
        .ok_or(IntegrationError::Failed)?;
    let plugin = IntegrationPlugin {
        declared: item["plugin"]["declared"]
            .as_bool()
            .ok_or(IntegrationError::Failed)?,
        runtime: match item["plugin"].get("runtime") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if s == "loaded" => Some(PluginRuntime::Loaded),
            Some(Value::String(s)) if s == "failed" => Some(PluginRuntime::Failed),
            _ => return Err(IntegrationError::Failed),
        },
        runtime_id: item["plugin"]["runtimeId"]
            .as_str()
            .filter(|s| valid_plain_text(s, 128))
            .map(str::to_owned),
    };
    let ambiguous = item.get("ambiguous") == Some(&Value::Bool(true));
    let mut scopes = Vec::new();
    if let Some(list) = item["scopes"].as_array() {
        for scope in list {
            match scope.as_str() {
                Some("global") if !scopes.contains(&IntegrationScope::Global) => {
                    scopes.push(IntegrationScope::Global)
                }
                Some("project") if !scopes.contains(&IntegrationScope::Project) => {
                    scopes.push(IntegrationScope::Project)
                }
                _ => {}
            }
        }
    }
    let version = item["version"]
        .as_str()
        .filter(|ver| valid_plain_text(ver, 64))
        .map(str::to_owned);
    let outdated = item.get("outdated") == Some(&Value::Bool(true));
    let state = match item["state"].as_str() {
        Some("absent") => RuntimeState::Absent,
        Some("inactive") => RuntimeState::Inactive,
        Some("failed") => RuntimeState::Failed,
        Some("unsupported") => RuntimeState::Unsupported,
        Some("non-conforming") => RuntimeState::NonConforming,
        Some("unknown") => RuntimeState::Unknown,
        Some("ok") => RuntimeState::Ok,
        _ => return Err(IntegrationError::Failed),
    };
    let status = if state == RuntimeState::Ok {
        item.get("status")
            .filter(|v| !v.is_null())
            .map(parse_status)
            .transpose()?
    } else {
        None
    };
    let configured_sources = parse_source_refs(item.get("configuredSources"));
    let configured_rules = parse_source_refs(item.get("configuredRules"));
    Ok(IntegrationView {
        id: id.to_owned(),
        display_name: display_name.to_owned(),
        family,
        summary,
        app: IntegrationApp {
            name: app_name.to_owned(),
            versions: app_versions,
        },
        docs,
        catalog_status,
        configured,
        plugin,
        ambiguous,
        scopes,
        configured_sources,
        configured_rules,
        version,
        outdated,
        state,
        status,
    })
}

fn parse_status(value: &Value) -> IntegrationResult<IntegrationStatus> {
    let version = value["version"]
        .as_str()
        .filter(|ver| valid_plain_text(ver, 64))
        .ok_or(IntegrationError::Failed)?
        .to_owned();
    let host = value
        .get("host")
        .filter(|v| !v.is_null())
        .map(|host| {
            let state = match host["state"].as_str() {
                Some("absent") => HostState::Absent,
                Some("incompatible") => HostState::Incompatible,
                Some("outdated") => HostState::Outdated,
                Some("ok") => HostState::Ok,
                Some("unknown") => HostState::Unknown,
                Some("unsupported") => HostState::Unsupported,
                _ => return Err(IntegrationError::Failed),
            };
            let action = match host.get("action") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) if s == "install" => Some(HostAction::Install),
                Some(Value::String(s)) if s == "update" => Some(HostAction::Update),
                _ => return Err(IntegrationError::Failed),
            };
            Ok(HostStatus {
                state,
                part_version: host["partVersion"]
                    .as_str()
                    .filter(|s| valid_plain_text(s, 64))
                    .map(str::to_owned),
                expected_range: host["expectedRange"]
                    .as_str()
                    .filter(|s| valid_plain_text(s, 64))
                    .map(str::to_owned),
                app_version: host["appVersion"]
                    .as_str()
                    .filter(|s| valid_display(s, 64))
                    .map(str::to_owned),
                action,
            })
        })
        .transpose()?;
    let connection = value
        .get("connection")
        .filter(|v| !v.is_null())
        .map(|conn| {
            let offers = match conn.get("offers") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let count = v
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .filter(|n| (*n as usize) <= MAX_OFFERS)
                        .ok_or(IntegrationError::Failed)?;
                    Some(count)
                }
            };
            let state = match conn.get("state") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(match s.as_str() {
                    "none" => ConnectionState::None,
                    "connected" => ConnectionState::Connected,
                    "signed_out" => ConnectionState::SignedOut,
                    "error" => ConnectionState::Error,
                    _ => return Err(IntegrationError::Failed),
                }),
                _ => return Err(IntegrationError::Failed),
            };
            Ok(ConnectionView { offers, state })
        })
        .transpose()?;
    let notices = value
        .get("notices")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .take(MAX_NOTICES)
                .filter_map(|v| v.as_str().filter(|s| valid_plain_text(s, 32)))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    Ok(IntegrationStatus {
        version,
        host,
        connection,
        notices,
    })
}
