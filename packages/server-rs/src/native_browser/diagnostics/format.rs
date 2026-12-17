use std::collections::BTreeMap;

use serde_json::Value;

pub(super) const MAX_TEXT: usize = 100_000;

const LEVELS: [&str; 4] = ["debug", "info", "warning", "error"];
const RESOURCE_TYPES: [&str; 11] = [
    "document",
    "stylesheet",
    "image",
    "media",
    "font",
    "script",
    "xhr",
    "fetch",
    "eventsource",
    "websocket",
    "manifest",
];
const REDACTED_HEADERS: [&str; 4] = ["cookie", "set-cookie", "authorization", "proxy-authorization"];

pub(super) fn level_rank(level: &str) -> usize {
    LEVELS.iter().position(|&l| l == level).unwrap_or(1)
}

pub(super) fn resource_type(raw: &str) -> &'static str {
    let lower = raw.to_ascii_lowercase();
    RESOURCE_TYPES.iter().copied().find(|&kind| kind == lower).unwrap_or("other")
}

pub(super) fn clip(text: &str, max: usize) -> (String, bool) {
    let mut out = String::new();
    let mut count = 0;
    let mut truncated = false;
    for ch in text.chars() {
        if count >= max {
            truncated = true;
            break;
        }
        out.push(ch);
        count += 1;
    }
    (out, truncated)
}

pub(super) fn extension_origin(input: Option<&str>) -> bool {
    let Some(input) = input.filter(|s| !s.is_empty()) else {
        return false;
    };
    let Ok(url) = reqwest::Url::parse(input) else {
        return false;
    };
    let scheme = if url.scheme() == "blob" {
        reqwest::Url::parse(url.path())
            .map(|inner| inner.scheme().to_owned())
            .unwrap_or_else(|_| url.scheme().to_owned())
    } else {
        url.scheme().to_owned()
    };
    matches!(
        scheme.as_str(),
        "chrome-extension" | "moz-extension" | "safari-web-extension" | "ms-browser-extension" | "extension"
    )
}

pub(super) fn extension_source(url: Option<&str>, stack: Option<&Value>) -> bool {
    if extension_origin(url) {
        return true;
    }
    let mut trace = stack;
    let mut depth = 0;
    while let Some(current) = trace
        && depth < 32
    {
        if current["callFrames"]
            .as_array()
            .is_some_and(|frames| frames.iter().any(|f| extension_origin(f["url"].as_str())))
        {
            return true;
        }
        trace = current.get("parent");
        depth += 1;
    }
    false
}

pub(super) fn trim_headers(raw: &BTreeMap<String, String>) -> (BTreeMap<String, String>, bool) {
    let mut kept = BTreeMap::new();
    let mut size = 0usize;
    let mut truncated = raw.len() > 100;
    for (key, value) in raw.iter().take(100) {
        let (name, name_cut) = clip(&key.to_ascii_lowercase(), 2_048);
        let text = if REDACTED_HEADERS.contains(&name.as_str()) { "<redacted>".to_owned() } else { value.clone() };
        let remaining = 16_000usize.saturating_sub(size + name.len());
        if remaining == 0 {
            truncated = true;
            break;
        }
        let (bounded, val_cut) = clip(&text, 2_000.min(remaining));
        truncated |= name_cut || val_cut;
        size += name.len() + bounded.len();
        kept.insert(name, bounded);
    }
    (kept, truncated)
}

pub(super) fn parse_headers(value: &Value) -> BTreeMap<String, String> {
    let Some(map) = value.as_object() else {
        return BTreeMap::new();
    };
    map.iter()
        .map(|(k, v)| {
            let text = match v {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            (k.to_ascii_lowercase(), text)
        })
        .collect()
}

pub(super) fn merge_headers(
    base: &BTreeMap<String, String>,
    overlay: &BTreeMap<String, String>,
) -> (BTreeMap<String, String>, bool) {
    let mut merged = base.clone();
    for (k, v) in overlay {
        merged.insert(k.clone(), v.clone());
    }
    trim_headers(&merged)
}

pub(super) fn is_text_mime(mime: &str) -> bool {
    let lower = mime.to_ascii_lowercase();
    let media = lower.split(';').next().unwrap_or("").trim();
    media.starts_with("text/")
        || matches!(
            media,
            "application/json" | "application/javascript" | "application/xml" | "application/x-www-form-urlencoded"
        )
        || (media.starts_with("application/") && (media.ends_with("+json") || media.ends_with("+xml")))
}

pub(super) fn bounded_json(items: &[Value], limit: usize) -> Vec<Value> {
    let start = items.len().saturating_sub(limit);
    let mut selected = Vec::new();
    let mut size = 0usize;
    for item in items[start..].iter().rev() {
        size += item.to_string().len();
        if size > MAX_TEXT {
            break;
        }
        selected.push(item.clone());
    }
    selected.reverse();
    selected
}
