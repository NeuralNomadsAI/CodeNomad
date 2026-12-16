//! Display formatting for completed Code Mode (`execute`) outputs.
use super::bounded_json;
use serde_json::{Map, Value};

const LIMIT: usize = 200_000;
const OUTPUT_LIMIT: usize = LIMIT * 4;
const MAX_DEPTH: usize = 64;
const MAX_UNWRAP: usize = 2;
const INLINE_ARRAY_MAX_ITEMS: usize = 6;
const INLINE_ARRAY_MAX_BYTES: usize = 60;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct FormattedOutput {
    pub(super) text: String,
    pub(super) language: Option<&'static str>,
}

pub(super) fn formatted_output(output: &str) -> Option<FormattedOutput> {
    if output.len() > LIMIT {
        return None;
    }
    let end = ["\n\nWarnings:\n", "\n\nLogs:\n"]
        .into_iter()
        .filter_map(|marker| output.find(marker))
        .min()
        .unwrap_or(output.len());
    let head = &output[..end];
    let tail = &output[end..];
    let trimmed = head.trim_start();
    if trimmed.starts_with('"') {
        let Value::String(unwrapped) = serde_json::from_str::<Value>(head).ok()? else {
            return None;
        };
        if let Some(data) = parse_json_container(&unwrapped, MAX_DEPTH) {
            return format_container(&data, tail);
        }
        if unwrapped.contains(['\n', '\r']) {
            let normalized = normalize_newlines(&unwrapped);
            if normalized.len().checked_add(tail.len())? > OUTPUT_LIMIT {
                return None;
            }
            return Some(FormattedOutput {
                text: normalized + tail,
                language: None,
            });
        }
        return None;
    }
    let data = parse_json_container(head, MAX_DEPTH)?;
    format_container(&data, tail)
}

fn format_container(data: &Value, tail: &str) -> Option<FormattedOutput> {
    let budget = OUTPUT_LIMIT.checked_sub(tail.len())?;
    if !needs_readable(data, MAX_DEPTH, MAX_UNWRAP) {
        let json = bounded_json(data, budget)?;
        return Some(FormattedOutput {
            text: json + tail,
            language: tail.is_empty().then_some("json"),
        });
    }
    let mut writer = BoundedWriter::new(budget);
    let ok = match data {
        Value::Object(map) => {
            write_object_entries(&mut writer, map, 0, false, MAX_DEPTH, MAX_UNWRAP)
        }
        Value::Array(items) => write_array_items(&mut writer, items, 0, MAX_DEPTH, MAX_UNWRAP),
        _ => false,
    };
    if !ok {
        return None;
    }
    let mut text = writer.into_string();
    text.push_str(tail);
    Some(FormattedOutput {
        text,
        language: None,
    })
}

fn parse_json_container(input: &str, max_depth: usize) -> Option<Value> {
    if max_depth == 0 {
        return None;
    }
    let trimmed = input.trim_start();
    if !trimmed.starts_with(['{', '[']) || exceeds_json_depth(trimmed, max_depth) {
        return None;
    }
    let value = serde_json::from_str::<Value>(input).ok()?;
    (matches!(value, Value::Object(_) | Value::Array(_)) && within_depth(&value, max_depth))
        .then_some(value)
}

fn exceeds_json_depth(text: &str, limit: usize) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut depth = 0usize;
    let mut in_string = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_string => {
                i += 2;
                continue;
            }
            b'"' => in_string = !in_string,
            b'[' | b'{' if !in_string => {
                depth += 1;
                if depth > limit {
                    return true;
                }
            }
            b']' | b'}' if !in_string => {
                depth = depth.saturating_sub(1);
            }
            _ => {}
        }
        i += 1;
    }
    false
}

fn within_depth(value: &Value, remaining: usize) -> bool {
    match value {
        Value::Array(items) => {
            remaining > 0 && items.iter().all(|item| within_depth(item, remaining - 1))
        }
        Value::Object(items) => {
            remaining > 0 && items.values().all(|item| within_depth(item, remaining - 1))
        }
        _ => true,
    }
}

fn needs_readable(value: &Value, remaining_depth: usize, remaining_unwraps: usize) -> bool {
    match value {
        Value::String(s) => {
            s.contains(['\n', '\r'])
                || (remaining_unwraps > 0
                    && remaining_depth > 0
                    && parse_json_container(s, remaining_depth).is_some())
        }
        Value::Array(items) => {
            remaining_depth > 0
                && items
                    .iter()
                    .any(|item| needs_readable(item, remaining_depth - 1, remaining_unwraps))
        }
        Value::Object(map) => {
            remaining_depth > 0
                && map
                    .values()
                    .any(|val| needs_readable(val, remaining_depth - 1, remaining_unwraps))
        }
        _ => false,
    }
}

struct BoundedWriter {
    buf: String,
    limit: usize,
    started: bool,
}

impl BoundedWriter {
    fn new(limit: usize) -> Self {
        Self {
            buf: String::new(),
            limit,
            started: false,
        }
    }

    fn push_str(&mut self, text: &str) -> bool {
        if self.buf.len().saturating_add(text.len()) > self.limit {
            return false;
        }
        self.buf.push_str(text);
        true
    }

    fn push_indent(&mut self, indent: usize) -> bool {
        let spaces = indent.saturating_mul(2);
        if self.buf.len().saturating_add(spaces) > self.limit {
            return false;
        }
        for _ in 0..spaces {
            self.buf.push(' ');
        }
        true
    }

    fn start_line(&mut self, indent: usize) -> bool {
        if self.started && !self.push_str("\n") {
            return false;
        }
        self.started = true;
        self.push_indent(indent)
    }

    fn into_string(self) -> String {
        self.buf
    }
}

fn write_object_entries(
    w: &mut BoundedWriter,
    map: &Map<String, Value>,
    indent: usize,
    first_prefixed: bool,
    remaining_depth: usize,
    remaining_unwraps: usize,
) -> bool {
    let child_depth = remaining_depth.saturating_sub(1);
    for (index, (key, raw_val)) in map.iter().enumerate() {
        if (index > 0 || !first_prefixed) && !w.start_line(indent) {
            return false;
        }
        if !write_key(w, key) {
            return false;
        }
        let unwrapped = match raw_val {
            Value::String(s) if remaining_unwraps > 0 && child_depth > 0 => {
                parse_json_container(s, child_depth)
            }
            _ => None,
        };
        let (val, child_unwraps) = match unwrapped.as_ref() {
            Some(nested) => (nested, remaining_unwraps - 1),
            None => (raw_val, remaining_unwraps),
        };
        let ok = match val {
            Value::Null => w.push_str(": null"),
            Value::Bool(b) => w.push_str(if *b { ": true" } else { ": false" }),
            Value::Number(n) => w.push_str(": ") && w.push_str(&n.to_string()),
            Value::String(s) if s.contains(['\n', '\r']) => {
                w.push_str(": |") && write_literal_lines(w, s, indent + 1)
            }
            Value::String(s) => w.push_str(": ") && write_inline_string(w, s),
            Value::Object(child) if child.is_empty() => w.push_str(": {}"),
            Value::Object(child) => {
                w.push_str(":")
                    && write_object_entries(w, child, indent + 1, false, child_depth, child_unwraps)
            }
            Value::Array(child) if child.is_empty() => w.push_str(": []"),
            Value::Array(child) => {
                if let Some(inline) = format_inline_array(child, child_depth, child_unwraps) {
                    w.push_str(": ") && w.push_str(&inline)
                } else {
                    w.push_str(":")
                        && write_array_items(w, child, indent + 1, child_depth, child_unwraps)
                }
            }
        };
        if !ok {
            return false;
        }
    }
    true
}

fn write_array_items(
    w: &mut BoundedWriter,
    items: &[Value],
    indent: usize,
    remaining_depth: usize,
    remaining_unwraps: usize,
) -> bool {
    let child_depth = remaining_depth.saturating_sub(1);
    for raw_item in items {
        let unwrapped = match raw_item {
            Value::String(s) if remaining_unwraps > 0 && child_depth > 0 => {
                parse_json_container(s, child_depth)
            }
            _ => None,
        };
        let (item, child_unwraps) = match unwrapped.as_ref() {
            Some(nested) => (nested, remaining_unwraps - 1),
            None => (raw_item, remaining_unwraps),
        };
        if !w.start_line(indent) {
            return false;
        }
        let ok = match item {
            Value::Null => w.push_str("- null"),
            Value::Bool(b) => w.push_str(if *b { "- true" } else { "- false" }),
            Value::Number(n) => w.push_str("- ") && w.push_str(&n.to_string()),
            Value::String(s) if s.contains(['\n', '\r']) => {
                w.push_str("- |") && write_literal_lines(w, s, indent + 1)
            }
            Value::String(s) => w.push_str("- ") && write_inline_string(w, s),
            Value::Object(child) if child.is_empty() => w.push_str("- {}"),
            Value::Object(child) => {
                w.push_str("- ")
                    && write_object_entries(w, child, indent + 1, true, child_depth, child_unwraps)
            }
            Value::Array(child) if child.is_empty() => w.push_str("- []"),
            Value::Array(child) => {
                if let Some(inline) = format_inline_array(child, child_depth, child_unwraps) {
                    w.push_str("- ") && w.push_str(&inline)
                } else {
                    w.push_str("-")
                        && write_array_items(w, child, indent + 1, child_depth, child_unwraps)
                }
            }
        };
        if !ok {
            return false;
        }
    }
    true
}

fn format_inline_array(
    items: &[Value],
    remaining_depth: usize,
    remaining_unwraps: usize,
) -> Option<String> {
    if items.len() > INLINE_ARRAY_MAX_ITEMS {
        return None;
    }
    let mut out = String::from("[");
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push_str(", ");
        }
        match item {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => out.push_str(&n.to_string()),
            Value::String(s) => {
                if s.contains(['\n', '\r', ',', '[', ']'])
                    || (remaining_unwraps > 0
                        && remaining_depth > 0
                        && parse_json_container(s, remaining_depth).is_some())
                {
                    return None;
                }
                if needs_inline_quotes(s) {
                    out.push_str(&serde_json::to_string(s).ok()?);
                } else {
                    out.push_str(s);
                }
            }
            Value::Array(_) | Value::Object(_) => return None,
        }
        if out.len() + 1 > INLINE_ARRAY_MAX_BYTES {
            return None;
        }
    }
    out.push(']');
    Some(out)
}

fn write_key(w: &mut BoundedWriter, key: &str) -> bool {
    if needs_inline_quotes(key) || key.contains(['\n', '\r', ':']) {
        let Ok(quoted) = serde_json::to_string(key) else {
            return false;
        };
        w.push_str(&quoted)
    } else {
        w.push_str(key)
    }
}

fn write_inline_string(w: &mut BoundedWriter, s: &str) -> bool {
    if needs_inline_quotes(s) {
        let Ok(quoted) = serde_json::to_string(s) else {
            return false;
        };
        w.push_str(&quoted)
    } else {
        w.push_str(s)
    }
}

fn needs_inline_quotes(s: &str) -> bool {
    s.is_empty()
        || s.starts_with(char::is_whitespace)
        || s.ends_with(char::is_whitespace)
        || s.chars().any(|c| (c < ' ' && c != '\t') || c == '\x7f')
}

fn normalize_newlines(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

fn write_literal_lines(w: &mut BoundedWriter, s: &str, indent: usize) -> bool {
    let normalized = normalize_newlines(s);
    let body = normalized.strip_suffix('\n').unwrap_or(&normalized);
    for line in body.split('\n') {
        if !w.push_str("\n") {
            return false;
        }
        if !line.is_empty() && (!w.push_indent(indent) || !w.push_str(line)) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_json_stays_pretty_json_with_json_language() {
        assert_eq!(
            formatted_output("{\"ok\":true}"),
            Some(FormattedOutput {
                text: "{\n  \"ok\": true\n}".into(),
                language: Some("json"),
            })
        );
        assert_eq!(
            formatted_output("{\"ok\":true}\n\nWarnings:\nfixture"),
            Some(FormattedOutput {
                text: "{\n  \"ok\": true\n}\n\nWarnings:\nfixture".into(),
                language: None,
            })
        );
    }

    #[test]
    fn multiline_shell_output_renders_readable_literal_block() {
        assert_eq!(
            formatted_output(
                "{\"exitCode\":0,\"stdout\":\"line 1\\n\\\"quoted\\\"\\nline 3\",\"stderr\":\"\"}"
            ),
            Some(FormattedOutput {
                text: "exitCode: 0\nstderr: \"\"\nstdout: |\n  line 1\n  \"quoted\"\n  line 3"
                    .into(),
                language: None,
            })
        );
        assert_eq!(
            formatted_output("{\"stdout\":\"line 1\\r\\nline 2\\r\\n\"}\n\nLogs:\ndone"),
            Some(FormattedOutput {
                text: "stdout: |\n  line 1\n  line 2\n\nLogs:\ndone".into(),
                language: None,
            })
        );
        assert_eq!(
            formatted_output(
                "{\"runs\":[{\"cmd\":\"git status\",\"items\":[],\"meta\":{},\"stdout\":\"M a.rs\\nM b.rs\\n\",\"tags\":[\"a\",\"b\"]}]}"
            ),
            Some(FormattedOutput {
                text: "runs:\n  - cmd: git status\n    items: []\n    meta: {}\n    stdout: |\n      M a.rs\n      M b.rs\n    tags: [a, b]"
                    .into(),
                language: None,
            })
        );
    }

    #[test]
    fn stringified_top_level_and_nested_json_unwrap_cleanly() {
        assert_eq!(
            formatted_output("\"line 1\\n\\\"quoted\\\"\\nline 2\""),
            Some(FormattedOutput {
                text: "line 1\n\"quoted\"\nline 2".into(),
                language: None,
            })
        );
        assert_eq!(formatted_output("\"single line\""), None);
        assert_eq!(
            formatted_output("\"{\\\"ok\\\":true}\""),
            Some(FormattedOutput {
                text: "{\n  \"ok\": true\n}".into(),
                language: Some("json"),
            })
        );
        assert_eq!(
            formatted_output("{\"result\":\"{\\\"output\\\":\\\"a\\\\nb\\\"}\"}"),
            Some(FormattedOutput {
                text: "result:\n  output: |\n    a\n    b".into(),
                language: None,
            })
        );
    }

    #[test]
    fn deep_nesting_and_oversized_readable_output_bail_out() {
        assert_eq!(
            formatted_output(&format!("{}0{}", "[".repeat(65), "]".repeat(65))),
            None
        );
        let deep_multiline = format!(
            "{}\"\\n{}\"{}",
            "{\"a\":".repeat(50),
            "x\\n".repeat(9_000),
            "}".repeat(50)
        );
        assert!(deep_multiline.len() <= LIMIT);
        assert_eq!(formatted_output(&deep_multiline), None);
    }
}
