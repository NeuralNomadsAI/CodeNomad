use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};

use super::protocol::{failure, unavailable, unsupported};
use super::{MAX_FILE_BYTES, URL_GUIDANCE};

const MAX_SCRIPT_UNITS: usize = 100_000;

pub(super) fn clean_ref(raw: &str) -> &str {
    raw.trim_start_matches('@')
}

pub(super) fn fields(kind: &str) -> Option<&'static [&'static str]> {
    Some(match kind {
        "tabs.list" | "tabs.focus" | "tabs.close" | "back" | "forward" | "reload" | "screenshot" => &[],
        "tabs.open" => &["url", "focus"],
        "navigate" => &["url"],
        "snapshot" => &["ref", "maxChars", "maxLines"],
        "find" => &["text", "maxChars", "maxLines"],
        "evaluate" => &["script", "expression", "code", "ref", "frameID"],
        "click" | "hover" => &["ref"],
        "files.upload" => &["ref", "paths"],
        "drag" => &["from", "to"],
        "fill" => &["ref", "text"],
        "fill_form" => &["fields"],
        "select" => &["ref", "values"],
        "check" => &["ref", "checked"],
        "press" => &["key"],
        "scroll" => &["deltaX", "deltaY"],
        "wait" => &["condition", "text", "url", "timeoutMs"],
        "console" => &["level", "limit"],
        "network.list" => &["urlContains", "resourceType", "limit"],
        "network.get" => &["id", "includeBody", "includeResponseBody", "maxBodyChars"],
        _ => return None,
    })
}

pub(super) fn default_option(key: &str, value: &Value) -> bool {
    match key {
        "focus" => *value == true,
        "ignoreCache" | "interactive" | "boxes" | "fullPage" => *value == false,
        "format" => *value == "png",
        "button" => *value == "left",
        "count" => value.as_u64() == Some(1),
        "modifiers" => value.as_array().is_some_and(Vec::is_empty),
        _ => false,
    }
}

/// `tabs.open` without an address shows the tab's preview as the application's button does.
pub(super) fn reveals(kind: &str, action: &Value) -> bool {
    kind == "tabs.open" && (action["url"].is_null() || action["url"] == "about:blank")
}

pub(super) fn command(kind: &str, action: &Value, files: &Value) -> Result<Value, Value> {
    if reveals(kind, action) {
        return Ok(json!({"action": "open"}));
    }
    let req_ref = |field: &str, msg: &str| {
        action[field].as_str().map(clean_ref).filter(|r| !r.is_empty()).ok_or_else(|| failure("operation_failed", msg))
    };
    Ok(match kind {
        "tabs.open" | "navigate" => {
            let bad_url = || unavailable(&format!("browser.{kind} without an allowed URL"), URL_GUIDANCE);
            let url = action["url"].as_str().ok_or_else(bad_url)?;
            let parsed = reqwest::Url::parse(url).map_err(|_| bad_url())?;
            if !matches!(parsed.scheme(), "http" | "https")
                || !parsed.username().is_empty()
                || parsed.password().is_some()
            {
                return Err(bad_url());
            }
            json!({"action": if kind == "tabs.open" { "open" } else { kind }, "url": url})
        }
        "snapshot" | "find" => {
            let mut command = json!({"action": "snapshot"});
            if let Some(reference) = action["ref"].as_str() {
                command["ref"] = json!(clean_ref(reference));
            }
            if kind == "find" {
                let text = action["text"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| failure("operation_failed", "find requires text."))?;
                command["query"] = json!(text);
            }
            command["budget"] = json!(action["maxChars"].as_u64().filter(|&n| n > 0).unwrap_or(20_000).min(100_000));
            command
        }
        "back" | "forward" | "reload" | "screenshot" => json!({"action": kind}),
        "evaluate" => evaluate_command(action)?,
        "click" => json!({ "action": "click", "ref": req_ref("ref", "click requires ref.")?, "noFilePicker": true }),
        "files.upload" => {
            let reference = req_ref("ref", "files.upload requires a file input ref.")?;
            // OpenCode authorizes lexical and resolved paths, then reads regular files into
            // Command.files. Never open action.paths here: OpenCode may use a different filesystem.
            json!({"action": "upload", "ref": reference, "files": upload_files(&action["paths"], files)?})
        }
        "hover" => json!({ "action": "hover", "ref": req_ref("ref", "hover requires ref.")? }),
        "drag" => json!({
            "action": "drag",
            "ref": req_ref("from", "drag requires from and to.")?,
            "to": req_ref("to", "drag requires from and to.")?,
        }),
        "fill" => json!({
            "action": "type",
            "ref": req_ref("ref", "fill requires ref and text.")?,
            "text": action["text"].as_str().ok_or_else(|| failure("operation_failed", "fill requires ref and text."))?,
            "clear": true,
        }),
        "select" => {
            let reference = req_ref("ref", "select requires ref and values.")?;
            let values: Vec<String> = action["values"]
                .as_array()
                .ok_or_else(|| failure("operation_failed", "select requires ref and values."))?
                .iter()
                .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                .collect();
            json!({
                "action": "select",
                "ref": reference,
                "values": values,
                "byValue": true,
            })
        }
        "press" => json!({
            "action": "press",
            "key": action["key"]
                .as_str()
                .filter(|k| !k.is_empty())
                .ok_or_else(|| failure("operation_failed", "press requires key."))?,
        }),
        "scroll" => json!({
            "action": "scroll",
            "delta": {
                "x": action["deltaX"].as_f64().unwrap_or(0.0),
                "y": action["deltaY"].as_f64().unwrap_or(0.0),
            }
        }),
        _ => return Err(unsupported(kind)),
    })
}

fn upload_files(paths: &Value, files: &Value) -> Result<Vec<Value>, Value> {
    let invalid = || failure("operation_failed", "OpenCode did not provide the requested upload files.");
    let paths = paths
        .as_array()
        .filter(|paths| (1..=8).contains(&paths.len()) && paths.iter().all(Value::is_string))
        .ok_or_else(invalid)?;
    let files = files.as_array().filter(|files| files.len() == paths.len()).ok_or_else(invalid)?;
    let mut remaining = MAX_FILE_BYTES;
    files
        .iter()
        .map(|file| {
            let name = file["name"].as_str().filter(|s| !s.is_empty() && s.len() <= 2_048).ok_or_else(invalid)?;
            let data = file["data"].as_str().ok_or_else(invalid)?;
            let too_large = || failure("operation_failed", "The selected upload files exceed 5 MiB in total.");
            if data.len() > remaining.div_ceil(3) * 4 {
                return Err(too_large());
            }
            let bytes = STANDARD.decode(data).map_err(|_| invalid())?.len();
            remaining = remaining.checked_sub(bytes).ok_or_else(too_large)?;
            Ok(json!({"name": name, "data": data}))
        })
        .collect()
}

fn evaluate_command(action: &Value) -> Result<Value, Value> {
    let mut script = None;
    for field in ["script", "expression", "code"] {
        if action[field].is_null() {
            continue;
        }
        let source = action[field]
            .as_str()
            .ok_or_else(|| failure("operation_failed", "evaluate requires a JavaScript string."))?;
        if script.is_some_and(|previous| previous != source) {
            return Err(failure(
                "operation_failed",
                "Conflicting script, expression or code. Pass one script to evaluate.",
            ));
        }
        script = Some(source);
    }
    let script = script.ok_or_else(|| failure("operation_failed", "evaluate requires script."))?;
    if script.encode_utf16().count() > MAX_SCRIPT_UNITS {
        return Err(failure("operation_failed", "The JavaScript script exceeds 100,000 UTF-16 code units."));
    }
    if !action["frameID"].is_null() {
        return Err(unavailable(
            "browser.evaluate with frameID",
            "In a direct Windows Rune (WebView2) preview, omit frameID to evaluate in the main page or on a ref. Use snapshot or find to inspect the page.",
        ));
    }
    let mut command = json!({ "action": "evaluate", "script": script });
    if !action["ref"].is_null() {
        let reference =
            action["ref"].as_str().ok_or_else(|| failure("operation_failed", "evaluate requires a valid ref."))?;
        let reference = reference.strip_prefix('@').unwrap_or(reference);
        let valid = reference.strip_prefix('e').is_some_and(|digits| {
            !digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit()) && digits.parse::<u64>().is_ok()
        });
        if !valid {
            return Err(failure(
                "operation_failed",
                "evaluate requires a valid ref. Use an element ref from a snapshot.",
            ));
        }
        command["ref"] = json!(reference);
    }
    Ok(command)
}
