//! Text projections shared by the tool card and its clipboard actions.
use super::{Tool, edit, read, search, shell, task, write};
use crate::strings::t;
use serde_json::Value;
use std::io;

pub(super) fn string<'a>(value: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .filter_map(|key| value[*key].as_str())
        .find(|text| !text.is_empty())
        .unwrap_or_default()
}

pub(super) fn path(tool: &Tool) -> &str {
    match tool.name.as_str() {
        "read" => read::path(tool),
        "edit" => edit::path(tool),
        _ => write::path(tool),
    }
}

pub(super) fn bounded_json(value: &Value, limit: usize) -> Option<String> {
    input_json(value, limit, false)
}

pub(super) fn input_json(value: &Value, limit: usize, partial: bool) -> Option<String> {
    struct Limited(Vec<u8>, usize);
    impl io::Write for Limited {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let count = bytes.len().min(self.1.saturating_sub(self.0.len()));
            if count == 0 && !bytes.is_empty() {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            self.0.extend_from_slice(&bytes[..count]);
            Ok(count)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut out = Limited(Vec::new(), limit);
    let serialized = serde_json::to_writer_pretty(&mut out, value);
    if serialized
        .as_ref()
        .is_err_and(|error| error.io_error_kind() != Some(io::ErrorKind::FileTooLarge) || !partial)
    {
        return None;
    }
    if serialized.is_err() {
        if let Err(error) = std::str::from_utf8(&out.0) {
            out.0.drain(error.valid_up_to()..);
        }
        out.0.extend_from_slice("…".as_bytes());
    }
    String::from_utf8(out.0).ok()
}

pub(super) fn raw_type(tool: &Tool) -> String {
    let trimmed = tool.name.trim();
    if trimmed.is_empty() {
        "unknown".into()
    } else {
        trimmed.chars().take(250).collect()
    }
}

pub(super) fn header_parts(tool: &Tool) -> (String, Option<String>) {
    let name = tool
        .name
        .trim()
        .strip_prefix("opencode_")
        .unwrap_or(tool.name.trim());
    let tool_type = raw_type(tool);
    let mut detail = String::new();
    if name == "invalid" && !string(&tool.input, &["tool"]).trim().is_empty() {
        detail.push_str(&label(string(&tool.input, &["tool"])));
    }
    let summary = match name {
        "read" | "edit" | "write" => {
            let path = path(tool);
            path.rsplit(['/', '\\'])
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or(path)
        }
        "bash" | "shell" => shell::summary(tool),
        "glob" | "grep" => search::pattern(tool),
        "webfetch" => string(&tool.input, &["url"]),
        _ => "",
    };
    if !summary.is_empty() {
        if !detail.is_empty() {
            detail.push(' ');
        }
        detail.extend(summary.chars().take(250));
    }
    if name == "websearch" {
        search::web_title(tool, &mut detail);
    }
    if task::is_task(tool) {
        let task_detail = task::detail(tool);
        if !task_detail.is_empty() {
            if !detail.is_empty() {
                detail.push(' ');
            }
            detail.push_str(&task_detail);
        }
    }
    match name {
        "read" => read::detail(tool, &mut detail),
        "bash" | "shell" => shell::detail(tool, &mut detail),
        _ => (),
    }
    let detail = detail.trim();
    let detail = if detail.is_empty() {
        None
    } else {
        Some(detail.to_owned())
    };
    (tool_type, detail)
}

#[cfg(test)]
pub(super) fn split_title(tool_type: String, full: String) -> (String, Option<String>) {
    let trimmed = full.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case(&tool_type) {
        return (tool_type, None);
    }
    if let Some(after) = strip_label_prefix(trimmed, &tool_type) {
        let rest = after.trim_start();
        if !rest.is_empty() {
            return (tool_type, Some(rest.to_owned()));
        }
    }
    (tool_type, Some(trimmed.to_owned()))
}

fn strip_label_prefix<'a>(title: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() || title.len() < prefix.len() || !title.is_char_boundary(prefix.len()) {
        return None;
    }
    if !title[..prefix.len()].eq_ignore_ascii_case(prefix) {
        return None;
    }
    let after = &title[prefix.len()..];
    if let Some(rest) = after.strip_prefix(" · ") {
        return Some(rest);
    }
    if after.starts_with(' ') || after.starts_with('[') {
        return Some(after);
    }
    None
}

/// Splits a renderer title into Solid's two-tier header (`(raw_lowercase_tool_type, detail)`),
/// stripping redundant leading tool labels only at word/delimiter boundaries.
pub(super) fn split_tool_title(tool: &Tool, full: String) -> (String, Option<String>) {
    let tool_type = raw_type(tool);
    let trimmed = full.trim();
    if trimmed.is_empty() {
        return (tool_type, None);
    }
    let normalized = tool
        .name
        .trim()
        .strip_prefix("opencode_")
        .unwrap_or(tool.name.trim());
    let display_label = label(normalized);
    let stripped = [tool_type.as_str(), normalized, display_label.as_str()]
        .into_iter()
        .filter(|candidate| !candidate.is_empty())
        .find_map(|candidate| {
            if trimmed.eq_ignore_ascii_case(candidate) {
                Some(None)
            } else {
                strip_label_prefix(trimmed, candidate).map(|after| {
                    let rest = after.trim_start();
                    (!rest.is_empty()).then(|| rest.to_owned())
                })
            }
        });
    match stripped {
        Some(detail) => (tool_type, detail),
        None => (tool_type, Some(trimmed.to_owned())),
    }
}

pub(super) fn title(tool: &Tool) -> String {
    let (tool_type, detail) = header_parts(tool);
    match detail {
        Some(detail) if !tool_type.is_empty() => format!("{tool_type} {detail}"),
        Some(detail) => detail,
        None => tool_type,
    }
}

pub(super) fn label(name: &str) -> String {
    let trimmed = name.trim();
    let normalized = trimmed.strip_prefix("opencode_").unwrap_or(trimmed);
    let key = match normalized {
        "" | "invalid" => "toolCall.renderer.toolName.invalid",
        "bash" | "shell" => "toolCall.renderer.toolName.shell",
        "webfetch" => "toolCall.renderer.toolName.fetch",
        "todowrite" => "toolCall.renderer.toolName.plan",
        "apply_patch" => "toolCall.renderer.toolName.applyPatch",
        "read" | "write" | "edit" | "patch" | "glob" | "grep" | "list" | "task" | "subagent"
        | "execute" | "skill" | "question" => {
            let mut chars = normalized.chars();
            return chars
                .next()
                .into_iter()
                .flat_map(char::to_uppercase)
                .chain(chars.take(249))
                .collect();
        }
        _ => return normalized.chars().take(250).collect(),
    };
    t(key).into()
}

pub(super) fn error(tool: &Tool) -> &str {
    shell::interrupted(tool).map_or(tool.error.as_str(), |(_, notice)| notice)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Formatted {
    Empty,
    Text(String, &'static str),
    TooLarge,
}

pub(super) fn format_unknown(value: &Value, limit: Option<usize>) -> Formatted {
    match value {
        Value::Null => Formatted::Empty,
        Value::String(s) => {
            if s.is_empty() {
                Formatted::Empty
            } else if limit.is_some_and(|max| s.len() > max) {
                Formatted::TooLarge
            } else {
                Formatted::Text(s.clone(), "text")
            }
        }
        Value::Bool(b) => Formatted::Text(b.to_string(), "text"),
        Value::Number(n) => Formatted::Text(n.to_string(), "text"),
        Value::Array(items) => {
            let mut out = String::new();
            for item in items {
                let sep = usize::from(!out.is_empty());
                let remaining = limit.map(|max| max.saturating_sub(out.len().saturating_add(sep)));
                let piece = match format_unknown(item, remaining) {
                    Formatted::Empty => continue,
                    Formatted::TooLarge => return Formatted::TooLarge,
                    Formatted::Text(piece, _) => piece,
                };
                if piece.is_empty() {
                    continue;
                }
                let add = piece.len() + sep;
                if limit.is_some_and(|max| out.len().saturating_add(add) > max) {
                    return Formatted::TooLarge;
                }
                if !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&piece);
            }
            if out.is_empty() {
                Formatted::Empty
            } else {
                Formatted::Text(out, "text")
            }
        }
        Value::Object(_) => {
            let json = match limit {
                Some(max) => input_json(value, max, false),
                None => serde_json::to_string_pretty(value).ok(),
            };
            match json {
                Some(json) => Formatted::Text(json, "json"),
                None => Formatted::TooLarge,
            }
        }
    }
}

pub(super) fn structured_output(tool: &Tool) -> Option<&Value> {
    if tool.name != "webfetch" || tool.status == "completed" || !tool.output.is_empty() {
        return None;
    }
    let value = tool.metadata.get("output")?;
    if value.is_null() || value.is_string() || value.as_array().is_some_and(Vec::is_empty) {
        return None;
    }
    Some(value)
}

pub(super) fn output<'a>(tool: &'a Tool, parts: &mut [&'a str; 4]) -> &'a str {
    let live = string(&tool.metadata, &["output", "preview"]);
    if shell::matches(tool) {
        *parts = shell::output(tool);
        "bash"
    } else if tool.name == "edit" {
        parts[0] = edit::output(tool, live);
        "diff"
    } else if tool.name == "write" {
        let (content, language) = write::output(tool);
        parts[0] = content;
        language
    } else if tool.name == "webfetch" {
        parts[0] = if tool.status == "completed" {
            &tool.output
        } else {
            tool.metadata["output"].as_str().unwrap_or_default()
        };
        "text"
    } else {
        parts[0] = if tool.output.is_empty() && tool.status != "completed" {
            live
        } else {
            &tool.output
        };
        "text"
    }
}

#[test]
fn nested_tool_arguments_stop_at_the_actual_pretty_json_budget() {
    let mut value = serde_json::json!(vec!["x"; 2300]);
    for _ in 0..100 {
        value = Value::Array(vec![value]);
    }
    let limit = crate::chat::document::TOOL_LIMIT;
    assert!(value.to_string().len() < limit);
    assert!(serde_json::to_string_pretty(&value).unwrap().len() > 400_000);
    assert!(input_json(&value, limit, false).is_none());
}

#[test]
fn format_unknown_skips_empty_nested_arrays_instead_of_marking_too_large() {
    assert_eq!(
        format_unknown(&serde_json::json!([[null], "ok"]), Some(1024)),
        Formatted::Text("ok".into(), "text")
    );
    assert_eq!(
        format_unknown(&serde_json::json!([[null, ""]]), Some(1024)),
        Formatted::Empty
    );
    assert_eq!(
        format_unknown(&serde_json::json!("abcdef"), Some(4)),
        Formatted::TooLarge
    );
    assert_eq!(
        format_unknown(&serde_json::json!(["ab", "cde"]), Some(4)),
        Formatted::TooLarge
    );
}

#[test]
fn ba22_split_title_requires_word_boundary_and_never_splits_questions_mid_word() {
    assert_eq!(
        split_title("Question".into(), "Questions en cours".into()),
        ("Question".into(), Some("Questions en cours".into()))
    );
    assert_eq!(
        split_title("Question".into(), "Questions".into()),
        ("Question".into(), Some("Questions".into()))
    );
    assert_eq!(
        split_title("Plan".into(), "Plan updated".into()),
        ("Plan".into(), Some("updated".into()))
    );
}

#[test]
fn ba45_tool_headers_keep_lowercase_technical_id_and_title_detail() {
    let decode_tool = |part: serde_json::Value| -> std::sync::Arc<Tool> {
        let msg = crate::history::decode_message(&serde_json::json!({
            "id": "m-ba45",
            "type": "assistant",
            "time": { "created": 1, "completed": 2 },
            "content": [part]
        }))
        .expect("decode tool message");
        msg.parts
            .into_iter()
            .find_map(|p| match p {
                codenomad_client::content::Part::Tool(tool) => Some(tool),
                _ => None,
            })
            .expect("tool part")
    };

    let shell_tool = decode_tool(serde_json::json!({
        "type": "tool",
        "id": "t-shell",
        "name": "shell",
        "state": {
            "status": "completed",
            "title": "git status",
            "input": { "command": "git status", "description": "git status" },
            "output": ""
        }
    }));
    assert_eq!(
        header_parts(&shell_tool),
        ("shell".into(), Some("git status".into()))
    );

    let question_tool = decode_tool(serde_json::json!({
        "type": "tool",
        "id": "t-question",
        "name": "question",
        "state": {
            "status": "completed",
            "input": {},
            "output": ""
        }
    }));
    assert_eq!(
        split_tool_title(&question_tool, "Questions".into()),
        ("question".into(), Some("Questions".into()))
    );
    assert_eq!(
        split_tool_title(&question_tool, "Questions en cours".into()),
        ("question".into(), Some("Questions en cours".into()))
    );
}
