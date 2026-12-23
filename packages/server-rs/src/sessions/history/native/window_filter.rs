//! The window filter: which rows stay visible and which assistant parts are removed. Mirrors
//! `navigation-store/filter.ts`; an unfiltered window only drops `synthetic`/`ignored` text.
use super::{super::WINDOW_FILTER_TOOLS, parse_fields::is_outline_space};
use serde_json::{Map, Value};

/// `MESSAGE_DISPLAY_LIMIT` and `MESSAGE_DISPLAY_TAIL` of `navigation-contract.ts`.
const DISPLAY_LIMIT: usize = 1000;
const DISPLAY_TAIL: usize = 500;

/// Rust `str::trim` white space for SQLite's `trim`.
const SPACES_SQL: &str = "char(9,10,11,12,13,32,133,160,5760,8192,8193,8194,8195,8196,8197,8198,8199,8200,8201,8202,8232,8233,8239,8287,12288)";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct WindowFilter {
    hide_all_tools: bool,
    /// One bit per `WINDOW_FILTER_TOOLS` entry.
    hidden: u16,
    hide_reasoning: bool,
    hide_system: bool,
}

fn tool_index(name: &str) -> Option<usize> {
    WINDOW_FILTER_TOOLS.iter().position(|tool| *tool == name)
}

impl WindowFilter {
    /// Reads the RPC `filter` object; `None` for anything it cannot represent.
    pub(crate) fn from_json(value: &Value) -> Option<Self> {
        let mut filter = Self::default();
        for (key, value) in value.as_object()? {
            match key.as_str() {
                "hideAllTools" => filter.hide_all_tools = value.as_bool()?,
                "hideReasoning" => filter.hide_reasoning = value.as_bool()?,
                "hideSystem" => filter.hide_system = value.as_bool()?,
                "hideTools" => {
                    for tool in value.as_array()? {
                        filter.hidden |= 1 << tool_index(tool.as_str()?)?;
                    }
                }
                _ => return None,
            }
        }
        (filter != Self::default()).then_some(filter)
    }

    fn hides(&self, bucket: &str) -> bool {
        tool_index(bucket).is_some_and(|i| self.hidden & (1 << i) != 0)
    }

    fn hides_tool(&self, name: Option<&Value>) -> bool {
        if self.hide_all_tools {
            return true;
        }
        let bucket = match name.and_then(Value::as_str) {
            Some("shell") => "bash",
            Some("subagent") => "task",
            Some(name) if tool_index(name).is_some() => name,
            _ => "other",
        };
        self.hides(bucket)
    }

    fn visible_parts_sql(&self, col: &str, kind: &str) -> String {
        let text = non_blank_text_sql(col, false);
        let mut parts = vec![format!("({kind}='text' AND {} AND {text})", ordinary_text_sql(col))];
        parts.push(if self.hide_all_tools || self.hides("task") {
            format!("{kind} IN ('file','skill','shell')")
        } else {
            format!("{kind} IN ('file','skill','shell','subagent_report')")
        });
        if !self.hide_reasoning {
            parts.push(format!("({kind}='reasoning' AND {text})"));
        }
        parts.push(format!(
            "({kind}='tool' AND (json_extract({col},'$.state.status') IS NULL OR json_extract({col},'$.state.status') IN ('pending','running','streaming')))"
        ));
        if self.hide_all_tools {
            return parts.join(" OR ");
        }
        // With `other` hidden only the named tools left visible pass; otherwise all but the hidden.
        let other = self.hides("other");
        let names: Vec<String> = WINDOW_FILTER_TOOLS
            .iter()
            .filter(|tool| **tool != "other" && self.hides(tool) != other)
            .flat_map(|tool| {
                let alias = match *tool {
                    "bash" => Some("shell"),
                    "task" => Some("subagent"),
                    _ => None,
                };
                [Some(*tool), alias]
            })
            .flatten()
            .map(|name| format!("'{name}'"))
            .collect();
        let raw_name = format!("coalesce(json_extract({col},'$.name'),json_extract({col},'$.tool'),'')");
        if self.hidden == 0 {
            parts.push(format!("{kind}='tool'"));
        } else if !names.is_empty() {
            let op = if other { "IN" } else { "NOT IN" };
            parts.push(format!("({kind}='tool' AND {raw_name} {op} ({}))", names.join(",")));
        }
        parts.join(" OR ")
    }

    /// The `CASE` that is 1 for a `session_message` row the filtered window shows.
    pub(super) fn keep_sql(&self, split: bool) -> String {
        let inline = format!(
            "EXISTS (SELECT 1 FROM json_each(data,'$.content') WHERE type='object' AND ({}))",
            self.visible_parts_sql("value", "json_extract(value,'$.type')")
        );
        let content = if split {
            format!(
                "EXISTS (SELECT 1 FROM session_part p WHERE p.message_id=session_message.id AND p.session_id=session_message.session_id AND ({})) \
                 OR (coalesce(json_array_length(data,'$.content'),0)>0 AND {inline})",
                self.visible_parts_sql("p.data", "p.type")
            )
        } else {
            inline
        };
        format!(
            "CASE \
               WHEN type IN ('user','compaction','shell') THEN 1 \
               WHEN type='system' THEN {system} \
               WHEN type='synthetic' THEN {synthetic} \
               WHEN type='idle' THEN CASE WHEN coalesce(json_type(data,'$.error'),'null')<>'null' THEN 1 ELSE 0 END \
               WHEN type='assistant' THEN CASE WHEN json_extract(data,'$.time.completed') IS NULL \
                 OR coalesce(json_type(data,'$.error'),'null')<>'null' OR {content} THEN 1 ELSE 0 END \
               ELSE 0 \
             END",
            system = u8::from(!self.hide_system),
            synthetic = u8::from(!(self.hide_all_tools || self.hides("task"))),
        )
    }
}

pub(super) fn non_blank_text_sql(col: &str, usage: bool) -> String {
    let bom = if usage { "||char(65279)" } else { "" };
    format!("(json_type({col},'$.text')='text' AND trim(json_extract({col},'$.text'),{SPACES_SQL}{bom})<>'')")
}

pub(super) fn ordinary_text_sql(col: &str) -> String {
    format!("(coalesce(json_extract({col},'$.synthetic'),0)=0 AND coalesce(json_extract({col},'$.ignored'),0)=0)")
}

fn js_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

fn hidden_text(part: &Map<String, Value>) -> bool {
    js_truthy(part.get("synthetic")) || js_truthy(part.get("ignored"))
}

fn visible_text(part: &Map<String, Value>) -> bool {
    part.get("text").and_then(Value::as_str).is_some_and(|s| s.chars().any(|c| !is_outline_space(c)))
}

#[derive(Default)]
struct MarkerRuns {
    t: usize,
    r: usize,
    x: usize,
    previous: u8,
}

impl MarkerRuns {
    /// Returns whether this marker starts a run, and the run's ordinal.
    fn advance(&mut self, kind: u8) -> (bool, usize) {
        let starts = kind == b'X' || kind != self.previous;
        self.previous = kind;
        let count = match kind {
            b'T' => &mut self.t,
            b'R' => &mut self.r,
            _ => &mut self.x,
        };
        if starts {
            *count += 1;
        }
        (starts, *count - 1)
    }
}

/// Where the transcript's displayed tail starts in a part list too long to show whole.
fn outline_tail(parts: &[Value]) -> Option<usize> {
    if parts.len() <= DISPLAY_LIMIT {
        return None;
    }
    let (mut count, mut tail) = (0, 0);
    for (i, item) in parts.iter().enumerate().rev() {
        let Some(part) = item.as_object() else { continue };
        let displayed = match part.get("type").and_then(Value::as_str) {
            Some("tool" | "reasoning") => true,
            Some("text") => part.get("text").is_some_and(Value::is_string) && !hidden_text(part),
            _ => false,
        };
        if !displayed {
            continue;
        }
        count += 1;
        if count == DISPLAY_TAIL {
            tail = i;
        }
        if count > DISPLAY_LIMIT {
            return Some(tail);
        }
    }
    None
}

/// Mirrors `stripHiddenAssistantParts`: drops server-owned projection keys, and on a completed
/// message removes hidden parts, numbering those that follow. Returns `true` when `content` lost
/// a part; `Err` for a shape only the plugin reproduces.
pub(super) fn strip_hidden_assistant_parts(
    obj: &mut Map<String, Value>,
    filter: Option<WindowFilter>,
) -> Result<bool, &'static str> {
    obj.remove("hiddenTechnicalAfter");
    obj.remove("separatedAnswer");
    obj.remove("priorTurnComplete");
    obj.remove("continuationPartIndex");

    let completed =
        obj.get("time").and_then(Value::as_object).and_then(|t| t.get("completed")).is_some_and(|v| !v.is_null());
    let Some(content) = obj.get("content").and_then(Value::as_array).filter(|_| completed) else {
        return Ok(false);
    };
    if filter.is_none()
        && !content.iter().any(|item| {
            item.as_object().is_some_and(|p| p.get("type").and_then(Value::as_str) == Some("text") && hidden_text(p))
        })
    {
        return Ok(false);
    }
    let mut tail = filter.and_then(|_| outline_tail(content));
    let Some(Value::Array(parts)) = obj.remove("content") else {
        return Ok(false);
    };
    let hide_reasoning = filter.is_some_and(|f| f.hide_reasoning);
    let mut runs = MarkerRuns::default();
    let (mut stripped, mut answered, mut separated) = (false, false, false);
    let mut separated_answer = false;
    let mut continuation = None;
    let mut display_parts = 0usize;
    let mut hidden_after: Option<usize> = None;
    let mut kept = Vec::with_capacity(parts.len());
    for (i, item) in parts.into_iter().enumerate() {
        let mut part = match item {
            Value::Object(part) => part,
            // JavaScript would spread an array into an object here.
            Value::Array(_) if stripped => return Err("window_array_part"),
            other => {
                kept.push(other);
                continue;
            }
        };
        match part.get("type").and_then(Value::as_str) {
            Some(kind @ ("text" | "reasoning")) => {
                let text = kind == "text";
                if text && hidden_text(&part) {
                    stripped = true;
                    continue;
                }
                let visible = visible_text(&part);
                let run = visible.then(|| runs.advance(if text { b'T' } else { b'R' }));
                if let (Some(start), Some((starts, _))) = (tail, run)
                    && i >= start
                {
                    if !starts && (text || !hide_reasoning) {
                        continuation = Some(i);
                    }
                    tail = None;
                }
                // U+FEFF has a visual marker but doesn't end a response for usage.
                if text
                    && visible
                    && part
                        .get("text")
                        .and_then(Value::as_str)
                        .is_some_and(|s| s.chars().any(|c| !is_outline_space(c) && c != '\u{feff}'))
                {
                    separated_answer |= separated;
                    answered = true;
                    hidden_after = None;
                }
                if !text && hide_reasoning {
                    if run.is_some() {
                        separated |= answered;
                        hidden_after = Some(display_parts);
                    } else if !answered {
                        hidden_after.get_or_insert(0);
                    }
                    stripped = true;
                    continue;
                }
                if !text || part.get("text").is_some_and(Value::is_string) {
                    display_parts += 1;
                }
                if stripped {
                    part.insert("partIndex".into(), Value::from(i));
                    if let Some((_, ordinal)) = run {
                        let field = if text { "textRunOrdinal" } else { "reasoningRunOrdinal" };
                        part.insert(field.into(), Value::from(ordinal));
                    }
                }
            }
            Some("tool") => {
                if tail.is_some_and(|start| i >= start) {
                    tail = None;
                }
                let (_, ordinal) = runs.advance(b'X');
                let status = part.get("state").and_then(|s| s.get("status")).filter(|s| !s.is_null());
                let active = status.is_none_or(|s| matches!(s.as_str(), Some("pending" | "running" | "streaming")));
                let name = part.get("name").filter(|n| !n.is_null()).or_else(|| part.get("tool"));
                if !active && filter.is_some_and(|f| f.hides_tool(name)) {
                    separated |= answered;
                    hidden_after = Some(display_parts);
                    stripped = true;
                    continue;
                }
                display_parts += 1;
                if stripped {
                    part.insert("partIndex".into(), Value::from(i));
                    part.insert("toolOrdinal".into(), Value::from(ordinal));
                }
            }
            kind => {
                if kind == Some("file") && part.get("name").and_then(Value::as_str).is_some_and(|n| !n.is_empty()) {
                    answered = true;
                    hidden_after = None;
                }
                if stripped {
                    part.insert("partIndex".into(), Value::from(i));
                }
            }
        }
        kept.push(Value::Object(part));
    }
    obj.insert("content".into(), Value::Array(kept));
    if stripped {
        if separated_answer {
            obj.insert("separatedAnswer".into(), Value::Bool(true));
        }
        if let Some(i) = continuation {
            obj.insert("continuationPartIndex".into(), Value::from(i));
        }
        if let Some(after) = hidden_after {
            obj.insert("hiddenTechnicalAfter".into(), Value::from(after));
        }
    }
    Ok(stripped)
}
