use serde_json::{Value, json};

pub(super) fn is_page_moved(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("changed")
        || lower.contains("navigation")
        || lower.contains("replaced")
        || lower.contains("stale")
        || lower.contains("no longer current")
}

pub(super) fn map_error(kind: &str, message: &str) -> Value {
    if kind == "evaluate" && message.starts_with("Page JavaScript") {
        return failure("operation_failed", message);
    }
    if message.contains("Unknown or stale ref") {
        return failure("stale_ref", &format!("{message}. Take a new snapshot."));
    }
    if message.contains("not implemented")
        || message.contains("not supported")
        || message.contains("unavailable in WebKit")
        || message.contains("diagnostics are unavailable")
        || message.contains("does not support diagnostics")
    {
        return unsupported(kind);
    }
    if is_page_moved(message) {
        return failure("document_changed", message);
    }
    failure("operation_failed", message)
}

/// Reads a checkbox/radio control's checked attribute after `[target_ref]`, ignoring quoted text.
pub(in crate::native_browser) fn check_state(line: &str, target_ref: &str) -> Option<&'static str> {
    let mut bare = String::with_capacity(line.len());
    let mut chars = line.chars();
    let mut in_quotes = false;
    while let Some(ch) = chars.next() {
        if in_quotes {
            if ch == '\\' {
                let _ = chars.next();
            } else if ch == '"' {
                in_quotes = false;
                bare.push('"');
            }
        } else if ch == '"' {
            in_quotes = true;
            bare.push('"');
        } else {
            bare.push(ch);
        }
    }
    let marker = format!("[{target_ref}]");
    let at = bare.find(&marker)?;
    let attrs = &bare[at + marker.len()..];
    for token in attrs.split_whitespace() {
        match token {
            "checked=mixed" => return Some("checked=mixed"),
            "checked" => return Some("checked"),
            "unchecked" => return Some("unchecked"),
            _ => {}
        }
    }
    None
}

/// Refuses clipboard and context-menu keyboard shortcuts from agents (OpenCode's `agentKeyRefusal`).
pub(in crate::native_browser) fn key_refusal(chord: &str) -> Option<&'static str> {
    let parts: Vec<&str> = if chord == "+" { vec!["+"] } else { chord.split('+').map(str::trim).collect() };
    if parts.is_empty() || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    let main = parts.last()?.to_ascii_lowercase();
    let mut ctrl_or_meta = false;
    let mut ctrl = false;
    let mut shift = false;
    for part in &parts[..parts.len() - 1] {
        match part.to_ascii_lowercase().as_str() {
            "control" | "ctrl" | "mod" => {
                ctrl = true;
                ctrl_or_meta = true;
            }
            "meta" | "cmd" | "command" => {
                ctrl_or_meta = true;
            }
            "shift" => {
                shift = true;
            }
            _ => {}
        }
    }
    let refused = (ctrl_or_meta && matches!(main.as_str(), "c" | "v" | "x"))
        || (main == "insert" && (shift || ctrl))
        || (shift && matches!(main.as_str(), "delete" | "del" | "f10"))
        || main == "contextmenu";
    refused.then_some(
        "Using clipboard or context-menu shortcuts is not available in the CodeNomad browser. Use fill or fill_form to enter text and snapshot to read page text.",
    )
}

/// OpenCode's URL wait pattern: globs (`*`) match the whole URL; plain text matches anywhere.
pub(in crate::native_browser) fn matches_url(url: &str, pattern: &str) -> bool {
    if !pattern.contains('*') {
        return url.contains(pattern);
    }
    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0;
    let bytes = pattern.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'*' {
            parts.push(&pattern[start..i]);
            while i < bytes.len() && bytes[i] == b'*' {
                i += 1;
            }
            start = i;
        } else {
            i += 1;
        }
    }
    parts.push(&pattern[start..]);
    let first = parts.first().copied().unwrap_or("");
    let last = parts.last().copied().unwrap_or("");
    if !url.starts_with(first) || !url.ends_with(last) {
        return false;
    }
    let mut offset = first.len();
    for part in &parts[1..parts.len().saturating_sub(1)] {
        let Some(found) = url[offset..].find(part) else {
            return false;
        };
        offset += found + part.len();
    }
    offset + last.len() <= url.len()
}

pub(super) fn unsupported(action: &str) -> Value {
    let hint = match action {
        "target inspection" => return unavailable(action, "Use snapshot or find to inspect the session's preview."),
        "evaluate" => {
            "Use snapshot or find to inspect the page. Evaluation requires a direct Windows Rune (WebView2) preview."
        }
        "files.upload" => "File upload requires Windows Rune (WebView2); use the file input ref.",
        "press" => "Native keyboard input requires Windows Rune (WebView2). Use snapshot or find to inspect the page.",
        "screenshot" => "PNG screenshots require Windows Rune (WebView2). Use snapshot or find to inspect the page.",
        "fill" | "fill_form" => "Native text entry requires Windows Rune (WebView2).",
        "tabs.close" => "Use the preview's own close control.",
        _ => {
            "Use tabs.list/open/focus, navigate, back, forward, reload, snapshot, find, screenshot, click, hover, drag, \
             fill, fill_form, select, check, press, scroll, wait, console or network (where supported)."
        }
    };
    unavailable(&format!("browser.{action}"), hint)
}

pub(super) fn unavailable(action: &str, hint: &str) -> Value {
    failure("unsupported", &format!("{action} is not available in the CodeNomad browser. {hint}"))
}

pub(super) fn success(value: Value) -> Value {
    json!({"type": "success", "result": {"value": value, "files": []}})
}

pub(in crate::native_browser) fn failure(code: &str, message: &str) -> Value {
    json!({"type": "failure", "code": code, "message": message.chars().take(2_000).collect::<String>()})
}
