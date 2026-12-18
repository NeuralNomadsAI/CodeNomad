use serde_json::Value;

use super::format::{MAX_TEXT, clip, extension_source};
use super::model::{ConsoleEntry, ConsoleSource};
use super::{Diagnostics, MAX_RETAINED_MESSAGES};

const MAX_CONSOLE_TEXT: usize = 2_000;

impl Diagnostics {
    fn add_message(&mut self, level: &'static str, text: &str, timestamp_ms: f64, source: Option<ConsoleSource>) {
        let id = self.next_id();
        let (clipped, truncated) = clip(text, MAX_CONSOLE_TEXT);
        self.messages.push_back(ConsoleEntry {
            id,
            timestamp_ms,
            level,
            text: clipped,
            text_truncated: truncated,
            source,
        });
        if self.messages.len() > MAX_RETAINED_MESSAGES {
            self.messages.pop_front();
            self.dropped_messages += 1;
        }
    }

    fn is_page_context(&self, context: Option<i64>, session: Option<&str>) -> bool {
        let Some(id) = context else { return true };
        self.contexts.get(&format!("{}:{id}", session.unwrap_or(""))).copied().unwrap_or(false)
    }

    pub(super) fn apply_console(&mut self, method: &str, event: &Value, session: Option<&str>, now_ms: f64) -> bool {
        match method {
            "Runtime.executionContextCreated" => {
                if let Some(id) = event["context"]["id"].as_i64() {
                    let aux = &event["context"]["auxData"];
                    let page = aux["frameId"].is_string() && aux["isDefault"] == true;
                    self.contexts.insert(format!("{}:{id}", session.unwrap_or("")), page);
                }
                true
            }
            "Runtime.executionContextDestroyed" => {
                if let Some(id) = event["executionContextId"].as_i64() {
                    self.contexts.remove(&format!("{}:{id}", session.unwrap_or("")));
                }
                true
            }
            "Runtime.executionContextsCleared" => {
                let prefix = format!("{}:", session.unwrap_or(""));
                self.contexts.retain(|k, _| !k.starts_with(&prefix));
                true
            }
            "Target.detachedFromTarget" => {
                if let Some(frame) = event["sessionId"].as_str() {
                    let prefix = format!("{frame}:");
                    self.contexts.retain(|k, _| !k.starts_with(&prefix));
                    let matching: Vec<String> =
                        self.chains.keys().filter(|k| k.starts_with(&prefix)).cloned().collect();
                    for key in matching {
                        self.fail_chain(&key, "Frame detached.");
                    }
                }
                true
            }
            "Runtime.consoleAPICalled" => {
                let ctx = event["executionContextId"].as_i64();
                if !self.is_page_context(ctx, session) || extension_source(None, event.get("stackTrace")) {
                    return true;
                }
                let kind = event["type"].as_str().unwrap_or("log");
                let level = match kind {
                    "debug" => "debug",
                    "warning" | "warn" => "warning",
                    "error" | "assert" => "error",
                    _ => "info",
                };
                let text = event["args"]
                    .as_array()
                    .map(|args| args.iter().map(format_remote_arg).collect::<Vec<_>>().join(" "))
                    .unwrap_or_default();
                let source =
                    event["stackTrace"]["callFrames"].as_array().and_then(|frames| frames.first()).and_then(|frame| {
                        let url = frame["url"].as_str().filter(|u| !u.is_empty())?;
                        Some(ConsoleSource {
                            url: clip(url, MAX_TEXT).0,
                            line: frame["lineNumber"].as_i64().unwrap_or(0) + 1,
                            column: frame["columnNumber"].as_i64().unwrap_or(0) + 1,
                        })
                    });
                let ts = event["timestamp"].as_f64().unwrap_or(now_ms);
                self.add_message(level, &text, ts, source);
                true
            }
            "Log.entryAdded" => {
                let entry = &event["entry"];
                if extension_source(entry["url"].as_str(), entry.get("stackTrace")) {
                    return true;
                }
                let raw_level = entry["level"].as_str().unwrap_or("info");
                let level = match raw_level {
                    "verbose" | "debug" => "debug",
                    "warning" => "warning",
                    "error" => "error",
                    _ => "info",
                };
                let source = entry["url"].as_str().filter(|u| !u.is_empty()).map(|url| ConsoleSource {
                    url: clip(url, MAX_TEXT).0,
                    line: entry["lineNumber"].as_i64().unwrap_or(0) + 1,
                    column: 1,
                });
                let ts = entry["timestamp"].as_f64().unwrap_or(now_ms);
                self.add_message(level, entry["text"].as_str().unwrap_or(""), ts, source);
                true
            }
            "Runtime.exceptionThrown" => {
                let err = &event["exceptionDetails"];
                let ctx = err["executionContextId"].as_i64();
                if (ctx.is_some() && !self.is_page_context(ctx, session))
                    || extension_source(err["url"].as_str(), err.get("stackTrace"))
                {
                    return true;
                }
                let text = err["exception"]["description"].as_str().or_else(|| err["text"].as_str()).unwrap_or("");
                let source = err["url"].as_str().filter(|u| !u.is_empty()).map(|url| ConsoleSource {
                    url: clip(url, MAX_TEXT).0,
                    line: err["lineNumber"].as_i64().unwrap_or(0) + 1,
                    column: err["columnNumber"].as_i64().unwrap_or(0) + 1,
                });
                let ts = event["timestamp"].as_f64().unwrap_or(now_ms);
                self.add_message("error", text, ts, source);
                true
            }
            _ => false,
        }
    }
}

fn format_remote_arg(arg: &Value) -> String {
    if let Some(value) = arg.get("value") {
        match value {
            Value::String(s) => return s.clone(),
            Value::Null => return "null".into(),
            other => return other.to_string(),
        }
    }
    if let Some(desc) = arg["description"].as_str() {
        return desc.to_owned();
    }
    if let Some(unserializable) = arg["unserializableValue"].as_str() {
        return unserializable.to_owned();
    }
    arg["type"].as_str().unwrap_or("undefined").to_owned()
}
