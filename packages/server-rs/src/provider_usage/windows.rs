use serde_json::{Value, json};

use super::{
    Provider, google,
    shared::{Fields, Quota, Usage},
};

fn name(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

pub(super) fn model_key(id: &str) -> String {
    let lower = id.to_ascii_lowercase();
    let id = lower.strip_prefix("models/").unwrap_or(&lower);
    id.split(|c: char| !c.is_ascii_alphanumeric()).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("-")
}

// The display name may omit the vendor. Both spellings describe the same weekly meter.
pub(super) fn model_window_key(label: &str) -> String {
    let key = model_key(name(label));
    key.strip_prefix("claude-").map(str::to_owned).unwrap_or(key)
}

pub(super) fn model_rank(key: &str, window: &str) -> Option<(bool, usize)> {
    let window = window.strip_prefix("claude-").unwrap_or(window);
    if key.is_empty() || window.is_empty() {
        return None;
    }
    // A family label covers its versions. A versioned label can have a dated model ID,
    // but Sonnet 4 and Sonnet 4.5 are separate limits.
    let versioned = window.bytes().any(|b| b.is_ascii_digit());
    key.match_indices(window)
        .any(|(start, _)| {
            let suffix = &key[start + window.len()..];
            (start == 0 || key[..start].ends_with('-'))
                && (suffix.is_empty()
                    || suffix.strip_prefix('-').is_some_and(|rest| {
                        let next = rest.split('-').next().unwrap_or_default();
                        !versioned || next.len() == 8 || !next.bytes().all(|b| b.is_ascii_digit())
                    }))
        })
        .then_some((versioned, window.split('-').count()))
}

pub(super) fn selected_model<'a>(models: &'a [(String, Fields)], key: &str) -> Option<&'a (String, Fields)> {
    models
        .iter()
        .filter_map(|row| model_rank(key, &model_window_key(&row.0)).map(|rank| (rank, row)))
        .max_by_key(|(rank, _)| *rank)
        .map(|(_, row)| row)
}

pub(super) fn include_model_windows(usage: &mut Usage, model: Option<&str>) {
    merge_model_windows(usage, model, false);
}

pub(super) fn merge_model_windows(usage: &mut Usage, model: Option<&str>, retain_scope: bool) {
    let Some(key) = model.map(model_key).filter(|key| !key.is_empty()) else { return };
    let models = std::mem::take(&mut usage.models);
    if let Some((id, values)) = selected_model(&models, &key) {
        if usage.windows.is_empty() && !retain_scope {
            usage.windows = values.clone();
        } else {
            usage.windows.extend(values.iter().map(|(k, v)| (format!("{k}:{}", name(id)), v.clone())));
        }
    }
}

pub(super) fn public(
    requested: &str,
    model: Option<&str>,
    provider: Option<&Provider>,
    name_label: &str,
    data: Quota,
    stamp: u64,
) -> Value {
    let mut body = json!({
        "requestedProviderId": requested, "providerId": provider.map(|p| p.id), "providerName":name_label,
        "configured":data.as_ref().map_or_else(|f| f.configured, |_| true), "supported":provider.is_some(),
        "ok":data.is_ok(), "fetchedAt":stamp, "windows":{},
    });
    if let Some(model) = model {
        body["modelId"] = json!(model);
    }
    match data {
        Ok(mut u) => {
            if provider.is_some_and(|p| p.id == "google") {
                for (id, values) in u.models {
                    if model.is_none_or(|m| m.is_empty() || google::model(m) == Some(&id)) {
                        u.windows.extend(values.into_iter().map(|(k, v)| (format!("{k}:{id}"), v)));
                    }
                }
            } else {
                include_model_windows(&mut u, model);
            }
            body["windows"] = json!(u.windows);
            if let Some(at) = u.at {
                body["fetchedAt"] = json!(at);
            }
            body.as_object_mut().unwrap().extend(u.extra);
        }
        Err(f) => {
            if let Some(reason) = f.reason {
                body["unavailableReason"] = json!(reason);
            }
            if let Some(code) = f.code {
                body["providerErrorCode"] = json!(code);
            }
            match f.reason {
                Some("openai-token-sharing-unsupported") => body["unavailableAction"] = json!("chatgpt-usage"),
                Some("opencode-go-key-expired") => body["unavailableAction"] = json!("opencode-go-new-key"),
                _ => {}
            }
        }
    }
    body
}
