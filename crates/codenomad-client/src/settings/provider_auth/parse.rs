//! JSON parsing and field sanitization for provider authentication catalogs and forms.
use super::{
    AccountSelection, AuthMethod, Connection, FieldCondition, FieldOption, FormField,
    FormFieldKind, ListedProvider, MAX_ERROR_LEN, MAX_ITEMS, MAX_LABEL, ProviderModel,
    ProviderSource, forms::is_http_url, valid_segment,
};
use crate::history::Result;
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub(super) fn parse_account_selection(value: &Value) -> Option<AccountSelection> {
    let supported = value["supported"].as_bool()?;
    let enabled = value["enabled"].as_bool()?;
    let mut logins = BTreeMap::new();
    if let Some(obj) = value["logins"].as_object() {
        for (cred_id, val) in obj.iter().take(MAX_ITEMS) {
            if valid_segment(cred_id)
                && let Some(mail) = email(val)
            {
                logins.insert(cred_id.clone(), mail);
            }
        }
    }
    Some(AccountSelection {
        supported,
        enabled,
        logins,
    })
}

pub(super) fn parse_catalog(
    integrations: &Value,
    providers: &Value,
    models: &Value,
    search: &Value,
) -> Result<Vec<ListedProvider>> {
    let integrations = integrations
        .as_array()
        .filter(|rows| rows.len() <= MAX_ITEMS)
        .ok_or("Invalid integrations")?;
    let providers = providers
        .as_array()
        .filter(|rows| rows.len() <= MAX_ITEMS)
        .ok_or("Invalid providers")?;
    let models = models.as_array().ok_or("Invalid models")?;
    let search: HashSet<&str> = search
        .as_array()
        .ok_or("Invalid search providers")?
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();

    let mut models_by_provider: BTreeMap<&str, Vec<ProviderModel>> = BTreeMap::new();
    for model in models {
        if let Some(pid) = model["providerID"].as_str() {
            let model_id = clean_label(&model["id"]).unwrap_or_default();
            if !model_id.is_empty() {
                let model_name = clean_label(&model["name"]).unwrap_or_else(|| model_id.clone());
                models_by_provider
                    .entry(pid)
                    .or_default()
                    .push(ProviderModel {
                        id: model_id,
                        name: model_name,
                        provider_id: pid.to_owned(),
                    });
            }
        }
    }

    let mut providers_by_integration: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    for provider in providers {
        let Some(pid) = clean_label(&provider["id"]) else {
            continue;
        };
        let key = clean_label(&provider["integrationID"]).unwrap_or_else(|| pid.clone());
        providers_by_integration.entry(key).or_default().push(pid);
    }

    let mut matched_provider_ids: HashSet<String> = HashSet::new();
    let mut listed: Vec<ListedProvider> = Vec::new();
    let mut listed_ids: HashSet<String> = HashSet::new();

    for integration in integrations {
        let Some(id) = clean_label(&integration["id"]) else {
            continue;
        };
        let name = clean_label(&integration["name"]).unwrap_or_else(|| id.clone());
        let mut provider_models = Vec::new();
        let mut has_provider_entry = false;
        if let Some(pids) = providers_by_integration.get(id.as_str()) {
            has_provider_entry = !pids.is_empty();
            for pid in pids {
                matched_provider_ids.insert(pid.clone());
                if let Some(items) = models_by_provider.get(pid.as_str()) {
                    provider_models.extend(items.iter().cloned());
                }
            }
        }
        let model_count = provider_models.len();
        let connections = parse_connections(&integration["connections"]);
        let methods = parse_methods(&integration["methods"]);
        let has_cred = connections
            .iter()
            .any(|c| matches!(c, Connection::Credential { .. }));
        let has_env = connections
            .iter()
            .any(|c| matches!(c, Connection::Env { .. }));
        let source = if has_cred {
            ProviderSource::Api
        } else if has_env {
            ProviderSource::Env
        } else if has_provider_entry {
            ProviderSource::Config
        } else {
            ProviderSource::Unknown
        };
        if search.contains(id.as_str()) && model_count == 0 {
            continue;
        }
        listed_ids.insert(id.clone());
        listed.push(ListedProvider {
            id,
            name,
            model_count,
            models: provider_models,
            source,
            can_connect: !methods.is_empty(),
            methods,
            connections,
            account_selection: AccountSelection::default(),
        });
    }

    for provider in providers {
        let Some(pid) = clean_label(&provider["id"]) else {
            continue;
        };
        if matched_provider_ids.contains(&pid) || listed_ids.contains(&pid) {
            continue;
        }
        let provider_models = models_by_provider
            .get(pid.as_str())
            .cloned()
            .unwrap_or_default();
        let model_count = provider_models.len();
        if search.contains(pid.as_str()) && model_count == 0 {
            continue;
        }
        let name = clean_label(&provider["name"]).unwrap_or_else(|| pid.clone());
        listed_ids.insert(pid.clone());
        listed.push(ListedProvider {
            id: pid,
            name,
            model_count,
            models: provider_models,
            source: ProviderSource::Custom,
            can_connect: false,
            methods: Vec::new(),
            connections: Vec::new(),
            account_selection: AccountSelection::default(),
        });
    }

    for (pid, provider_models) in models_by_provider {
        let model_count = provider_models.len();
        if matched_provider_ids.contains(pid)
            || listed_ids.contains(pid)
            || (search.contains(pid) && model_count == 0)
        {
            continue;
        }
        let Some(id) = clean_str_label(pid) else {
            continue;
        };
        listed_ids.insert(id.clone());
        listed.push(ListedProvider {
            name: id.clone(),
            id,
            model_count,
            models: provider_models,
            source: ProviderSource::Unknown,
            can_connect: false,
            methods: Vec::new(),
            connections: Vec::new(),
            account_selection: AccountSelection::default(),
        });
    }

    listed.sort_by_cached_key(|row| (row.name.to_lowercase(), row.id.to_lowercase()));
    Ok(listed)
}

fn parse_connections(value: &Value) -> Vec<Connection> {
    let Some(rows) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rows.iter().take(MAX_ITEMS) {
        let needs_auth = (entry["status"]["status"] == "needs_auth")
            .then(|| sanitize_text(&entry["status"]["message"]))
            .flatten();
        match entry["type"].as_str() {
            Some("credential") => {
                let Some(label) = clean_label(&entry["label"]) else {
                    // Invalid primary credential must never promote a secondary account.
                    if out.is_empty() {
                        return Vec::new();
                    }
                    continue;
                };
                let id = clean_token(&entry["id"]).unwrap_or_default();
                let method = entry["method"].as_str().unwrap_or("key").to_owned();
                out.push(Connection::Credential {
                    id,
                    label,
                    method,
                    needs_auth,
                });
            }
            Some("env") => {
                let Some(name) = clean_label(&entry["name"]) else {
                    if out.is_empty() {
                        return Vec::new();
                    }
                    continue;
                };
                out.push(Connection::Env { name, needs_auth });
            }
            _ if out.is_empty() => break,
            _ => {}
        }
    }
    out
}

fn parse_methods(value: &Value) -> Vec<AuthMethod> {
    let Some(rows) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rows.iter().take(64) {
        match entry["type"].as_str() {
            Some("key") => out.push(AuthMethod::Key {
                label: clean_label(&entry["label"]),
                form: parse_form_fields(&entry["form"]),
            }),
            Some("oauth") => {
                if let Some(id) = clean_token(&entry["id"]) {
                    out.push(AuthMethod::OAuth {
                        id,
                        label: clean_label(&entry["label"]).unwrap_or_default(),
                        form: parse_form_fields(&entry["form"]),
                    });
                }
            }
            Some("command") => {
                if let Some(id) = clean_token(&entry["id"]) {
                    let command = entry["command"]
                        .as_array()
                        .map(|arr| arr.iter().filter_map(sanitize_text).collect::<Vec<_>>())
                        .unwrap_or_default();
                    out.push(AuthMethod::Command {
                        id,
                        label: clean_label(&entry["label"]).unwrap_or_default(),
                        command,
                    });
                }
            }
            Some("external") => {
                if let Some(id) = clean_token(&entry["id"]) {
                    out.push(AuthMethod::External {
                        id,
                        label: clean_label(&entry["label"]).unwrap_or_default(),
                        form: parse_form_fields(&entry["form"]),
                    });
                }
            }
            _ => {}
        }
    }
    out
}

pub(super) fn parse_form_fields(value: &Value) -> Vec<FormField> {
    let Some(rows) = value.as_array() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rows.iter().take(64) {
        let Some(key) = clean_label(&entry["key"]) else {
            continue;
        };
        let title = clean_label(&entry["title"])
            .or_else(|| clean_label(&entry["label"]))
            .unwrap_or_else(|| key.clone());
        let description = sanitize_text(&entry["description"]);
        let hidden = entry["hidden"].as_bool().unwrap_or(false);
        let when = entry["when"]
            .as_array()
            .map(|conds| {
                conds
                    .iter()
                    .filter_map(|c| {
                        let k = clean_label(&c["key"])?;
                        let op = c["op"].as_str()?;
                        if !matches!(op, "eq" | "neq") {
                            return None;
                        }
                        Some(FieldCondition {
                            key: k,
                            equal: op == "eq",
                            value: c["value"].clone(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let kind = match entry["type"].as_str() {
            Some("string") => FormFieldKind::String {
                required: entry["required"].as_bool().unwrap_or(false),
                placeholder: sanitize_text(&entry["placeholder"]),
                default: entry["default"].as_str().map(str::to_owned),
                format: entry["format"].as_str().map(str::to_owned),
                pattern: entry["pattern"].as_str().map(str::to_owned),
                min_length: entry["minLength"].as_u64().map(|n| n as usize),
                max_length: entry["maxLength"].as_u64().map(|n| n as usize),
                options: parse_field_options(&entry["options"]),
                custom: entry["custom"].as_bool().unwrap_or(false),
            },
            Some(kind @ ("number" | "integer")) => FormFieldKind::Number {
                integer: kind == "integer",
                required: entry["required"].as_bool().unwrap_or(false),
                default: entry["default"].as_f64().filter(|n| n.is_finite()),
                min: entry["minimum"].as_f64().filter(|n| n.is_finite()),
                max: entry["maximum"].as_f64().filter(|n| n.is_finite()),
            },
            Some("boolean") => FormFieldKind::Boolean {
                required: entry["required"].as_bool().unwrap_or(false),
                default: entry["default"].as_bool(),
            },
            Some("multiselect") => FormFieldKind::Multiselect {
                required: entry["required"].as_bool().unwrap_or(false),
                default: entry["default"].as_array().map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect()
                }),
                min_items: entry["minItems"].as_u64().map(|n| n as usize),
                max_items: entry["maxItems"].as_u64().map(|n| n as usize),
                options: parse_field_options(&entry["options"]),
                custom: entry["custom"].as_bool().unwrap_or(false),
            },
            Some("external") => {
                let Some(url) = entry["url"].as_str().filter(|u| is_http_url(u)) else {
                    continue;
                };
                FormFieldKind::External {
                    url: url.to_owned(),
                }
            }
            _ => continue,
        };
        out.push(FormField {
            key,
            title,
            description,
            hidden,
            when,
            kind,
        });
    }
    out
}

fn parse_field_options(value: &Value) -> Vec<FieldOption> {
    value
        .as_array()
        .map(|arr| {
            arr.iter()
                .take(128)
                .filter_map(|item| {
                    let val = item["value"].as_str()?.to_owned();
                    let label = clean_label(&item["label"]).unwrap_or_else(|| val.clone());
                    Some(FieldOption {
                        value: val,
                        label,
                        description: sanitize_text(&item["description"]),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn clean_label(value: &Value) -> Option<String> {
    clean_str_label(value.as_str()?)
}

fn clean_str_label(s: &str) -> Option<String> {
    (!s.is_empty()
        && s.chars().take(MAX_LABEL + 1).count() <= MAX_LABEL
        && !s.contains(char::is_control))
    .then(|| s.to_owned())
}

pub(super) fn clean_token(value: &Value) -> Option<String> {
    value
        .as_str()
        .filter(|s| valid_segment(s))
        .map(str::to_owned)
}

pub(super) fn sanitize_text(value: &Value) -> Option<String> {
    sanitize_str(value.as_str()?, MAX_ERROR_LEN)
}

pub(super) fn sanitize_str(s: &str, max_chars: usize) -> Option<String> {
    let cleaned: String = s
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(max_chars)
        .collect();
    let trimmed = cleaned.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

fn email(value: &Value) -> Option<String> {
    let email = value.as_str()?;
    let (local, domain) = email.split_once('@')?;
    let (host, suffix) = domain.rsplit_once('.')?;
    (!local.is_empty()
        && !host.is_empty()
        && !suffix.is_empty()
        && !domain.contains('@')
        && email.encode_utf16().take(255).count() <= 254
        && !email.chars().any(|c| c.is_control() || c.is_whitespace()))
    .then(|| email.to_owned())
}
