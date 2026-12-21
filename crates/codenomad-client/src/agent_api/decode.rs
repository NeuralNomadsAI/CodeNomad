use super::types::{
    Form, FormKind, FormLocation, FormOwner, Model, ModelLimit, Permission, ToolSource, target,
    tool_source,
};
use crate::history::{Result, valid_id};
use serde_json::{Value, json};

fn string(value: &Value, max: usize) -> Result<String> {
    value
        .as_str()
        .filter(|s| s.len() <= max)
        .map(str::to_string)
        .ok_or_else(|| "invalid control string".into())
}
fn model_cost(raw: &Value) -> Value {
    let entry = raw.get(0).unwrap_or(raw);
    json!({
        "input": entry["input"].as_f64().unwrap_or(0.0),
        "output": entry["output"].as_f64().unwrap_or(0.0),
    })
}

fn limit_u64(value: &Value) -> Option<u64> {
    if let Some(n) = value.as_u64() {
        return Some(n);
    }
    value
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0.0 && n.fract() == 0.0 && *n <= 9_007_199_254_740_991.0)
        .map(|n| n as u64)
}

fn decode_model_limit(value: &Value) -> Option<ModelLimit> {
    let map = value.as_object()?;
    let limit = ModelLimit {
        input: map.get("input").and_then(limit_u64),
        context: map.get("context").and_then(limit_u64),
        output: map.get("output").and_then(limit_u64),
    };
    (limit.input.is_some() || limit.context.is_some() || limit.output.is_some()).then_some(limit)
}

pub fn models(value: &Value) -> Result<Vec<Model>> {
    models_with_providers(value, &std::collections::BTreeMap::new())
}

pub fn models_with_providers(
    value: &Value,
    provider_names: &std::collections::BTreeMap<String, String>,
) -> Result<Vec<Model>> {
    let rows = value["data"]
        .as_array()
        .filter(|v| v.len() <= 2048)
        .ok_or("invalid model catalogue")?;
    let mut out = vec![];
    for row in rows.iter().filter(|r| r["enabled"] == true) {
        let id = string(&row["id"], 512)?;
        let provider = string(&row["providerID"], 256)?;
        let name = string(&row["name"], 512)?;
        if id.is_empty() || provider.is_empty() {
            return Err("empty model identity".into());
        }
        let provider_label = provider_names
            .get(&provider)
            .map(String::as_str)
            .or_else(|| {
                row["providerName"]
                    .as_str()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or(&provider);
        let cost = model_cost(&row["cost"]);
        let included = cost["input"].as_f64() == Some(0.0) && cost["output"].as_f64() == Some(0.0);
        let limit = decode_model_limit(&row["limit"]);
        out.push(Model {
            reference: json!({"id":id,"providerID":provider}),
            label: format!("{provider_label} · {name}"),
            included,
            limit,
        });
        if let Some(variants) = row["variants"].as_array().filter(|v| v.len() <= 32) {
            for variant in variants {
                let v = string(&variant["id"], 256)?;
                if v == "default" {
                    continue;
                }
                let variant_limit = decode_model_limit(&variant["limit"]).or(limit);
                out.push(Model {
                    reference: json!({"id":id,"providerID":provider,"variant":v}),
                    label: format!("{provider_label} · {name} · {v}"),
                    included,
                    limit: variant_limit,
                });
            }
        }
        if out.len() > 4096 {
            return Err("model catalogue bound reached".into());
        }
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|m| seen.insert(m.reference.to_string()));
    Ok(out)
}
pub fn permissions(value: &Value, session: &str) -> Result<Vec<Permission>> {
    crate::agent_permissions::parse_value(value, session)
}
pub(super) fn parse_form_location(
    value: &Value,
    fallback_dir: Option<&str>,
) -> Option<FormLocation> {
    let valid_dir = |s: &str| !s.trim().is_empty() && !s.contains('\0') && s.len() <= 4096;
    let directory = value["directory"]
        .as_str()
        .filter(|d| valid_dir(d))
        .or_else(|| fallback_dir.filter(|d| valid_dir(d)))?
        .to_owned();
    let workspace_id = value["workspaceID"]
        .as_str()
        .filter(|id| !id.trim().is_empty() && !id.contains('\0') && id.len() <= 256)
        .map(str::to_owned);
    Some(FormLocation {
        directory,
        workspace_id,
    })
}

fn valid_tool_call_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 512 && !id.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn has_question_tool_provenance(metadata: &Value, tool: Option<&ToolSource>) -> bool {
    if tool.is_some_and(|source| valid_tool_call_id(&source.call)) {
        return true;
    }
    let Some(tool_obj) = metadata.get("tool").and_then(Value::as_object) else {
        return false;
    };
    let valid_message = tool_obj
        .get("messageID")
        .and_then(Value::as_str)
        .is_some_and(valid_id);
    let valid_call = tool_obj
        .get("id")
        .and_then(Value::as_str)
        .is_some_and(valid_tool_call_id);
    valid_message && valid_call
}

fn decode_form_row(
    row: &Value,
    owner: FormOwner,
    seen: &mut std::collections::HashSet<String>,
) -> Result<Form> {
    let id = string(&row["id"], 256)?;
    let title = string(&row["title"], 4096)?;
    let fields = row["fields"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 32)
        .ok_or("invalid question fields")?;
    if !valid_id(&id) || !seen.insert(id.clone()) {
        return Err("invalid question identity".into());
    }
    let metadata = &row["metadata"];
    let source = metadata
        .get("tool")
        .filter(|v| v.is_object())
        .or_else(|| metadata.get("source").filter(|v| v.is_object()))
        .unwrap_or(&Value::Null);
    let explicit = |keys: &[&str]| {
        keys.iter()
            .find_map(|key| source.get(*key))
            .or_else(|| {
                keys.iter()
                    .filter(|key| **key != "id")
                    .find_map(|key| metadata.get(*key))
            })
            .unwrap_or(&Value::Null)
    };
    let tool = target(
        explicit(&["messageID", "messageId"]),
        explicit(&["id", "callID", "callId"]),
    )
    .or_else(|| tool_source(row));
    let kind = (!matches!(owner, FormOwner::Global(_))
        && row["sessionID"] != "global"
        && metadata
            .as_object()
            .and_then(|map| map.get("kind"))
            .and_then(Value::as_str)
            == Some("question")
        && has_question_tool_provenance(metadata, tool.as_ref()))
    .then_some(FormKind::Question);
    Ok(Form {
        id,
        title,
        fields: fields.clone(),
        tool,
        kind,
        infer_websearch: metadata["kind"] == "websearch.provider",
        owner,
    })
}

pub(super) fn decode_workspace_form_rows(
    rows: &[Value],
    active_session: &str,
    include_other_sessions: bool,
    location: &Option<FormLocation>,
    seen: &mut std::collections::HashSet<String>,
    out: &mut Vec<Form>,
) -> bool {
    // The broker can return 1024 rows, including the active session's separate queue.
    const MAX_ROWS: usize = 1024;
    let mut complete = rows.len() <= MAX_ROWS;
    for row in rows.iter().take(MAX_ROWS) {
        let Some(sid) = row["sessionID"].as_str().filter(|id| valid_id(id)) else {
            complete = false;
            continue;
        };
        let owner = if sid == "global" {
            FormOwner::Global(location.clone())
        } else if include_other_sessions && sid != active_session {
            FormOwner::OtherSession(sid.to_owned())
        } else {
            continue;
        };
        if out.len() >= 128 {
            return false;
        }
        match decode_form_row(row, owner, seen) {
            Ok(form) => out.push(form),
            Err(_) => complete = false,
        }
    }
    complete
}

pub fn forms(value: &Value, session: &str) -> Result<Vec<Form>> {
    let mut out = vec![];
    let mut seen = std::collections::HashSet::new();
    let rows = value["data"]
        .as_array()
        .filter(|v| v.len() <= 128)
        .ok_or("pending request bound reached")?;
    for row in rows {
        if row["sessionID"] != session {
            return Err("foreign question".into());
        }
        out.push(decode_form_row(row, FormOwner::Session, &mut seen)?);
    }
    Ok(out)
}
